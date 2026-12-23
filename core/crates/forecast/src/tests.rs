use pacer_domain::{
    AccountId, Amount, Extras, LimitReading, LimitScope, ProviderId, SourceId, Unit, UtcMs,
    WindowId, WindowKind, WriterId, Zone,
};

use crate::{
    CHOSEN_FROM, FIRST, Forecast, History, Instead, KEPT, Rule, Series, Spend, forecast, replay,
};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// Midnight, UTC.
const T0: i64 = 1_796_342_400_000;

fn reading(account: &str, at: i64, percent: f64, resets: Option<i64>, length: i64) -> LimitReading {
    LimitReading {
        provider: ProviderId::new("claude-code"),
        writer: WriterId::new("w1"),
        other_writers: vec![],
        at: UtcMs(at),
        undated: false,
        source: SourceId::new("statusline"),
        account: Some(AccountId::in_realm("anthropic", account)),
        linked: false,
        session: None,
        unheard: false,
        login: None,
        window: WindowId::new("a window"),
        label: None,
        kind: WindowKind::Rolling,
        length_ms: Some(length),
        scope: LimitScope::Account,
        scope_of: None,
        scope_is_number: false,
        amount: Amount::share(percent / 100.0),
        step: Some(0.01),
        low_by: None,
        starts: None,
        resets: resets.map(UtcMs),
        at_end: vec![],
        refusing: None,
        binding: None,
        severity: None,
        extras: Extras::default(),
    }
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

/// `windows` windows of `length`, back to back from `from`, read every `every`: some busy,
/// some quiet, in whole percents, with the moment of reset said a little differently each time.
fn history(
    account: &str,
    seed: u64,
    from: i64,
    length: i64,
    windows: usize,
    every: i64,
) -> Vec<LimitReading> {
    let mut dice = Dice(seed);
    let mut out = vec![];
    for nth in 0..windows {
        let start = from + nth as i64 * length;
        let resets = start + length;
        let busy = dice.next();
        let mut level: f64 = 0.0;
        let mut at = start + (dice.next() * every as f64) as i64;
        while at < resets {
            if dice.next() < busy {
                level += dice.next() * 4.0;
            }
            let jitter = (dice.next() * 1_000.0) as i64 - 500;
            out.push(reading(
                account,
                at,
                level.min(100.0).round(),
                Some(resets + jitter),
                length,
            ));
            at += every;
        }
    }
    out
}

/// As [`history`], with what a real one has as well: answers that came late and say no time,
/// a limit given back early now and then, and windows that began before the one before them
/// was due to end, and so begin later than the others.
fn eventful(account: &str, seed: u64, from: i64, length: i64, windows: usize) -> Vec<LimitReading> {
    let every = 10 * MINUTE;
    let mut dice = Dice(seed);
    let mut out = vec![];
    let mut start = from;
    for nth in 0..windows {
        let resets = start + length;
        let busy = dice.next();
        let (falls, early) = (nth % 7 == 3, nth % 9 == 5);
        // Given back at six tenths, or the next began at seven.
        let until = if early {
            start + length * 7 / 10
        } else {
            resets
        };
        let mut level: f64 = 0.0;
        let mut at = start + (dice.next() * every as f64) as i64;
        while at < until {
            if dice.next() < busy {
                level += dice.next() * 4.0;
            }
            if falls && at >= start + length * 6 / 10 {
                level = 1.0;
            }
            let jitter = (dice.next() * 1_000.0) as i64 - 500;
            let percent = level.min(100.0).round();
            out.push(reading(account, at, percent, Some(resets + jitter), length));
            if dice.next() < 0.1 {
                let mut late = reading(account, at + MINUTE, percent + 3.0, None, length);
                late.undated = true;
                out.push(late);
            }
            at += every;
        }
        start = until;
    }
    out
}

fn series(readings: &[LimitReading]) -> Series {
    Series::of(readings).unwrap()
}

/// What paid for each rise of `readings`, of one account in the order they were read: so many
/// dollars a point at the time, spent a minute before the reading that showed it.
fn paid(readings: &[LimitReading], dollars_a_point: impl Fn(i64) -> f64) -> Vec<(i64, f64)> {
    let mut level = 0.0;
    let mut resets = None;
    let mut out = vec![];
    for reading in readings.iter().filter(|it| !it.undated) {
        let percent = reading.amount.used_fraction().unwrap() * 100.0;
        let new = resets.is_none_or(|resets: i64| reading.resets.unwrap().0 > resets + MINUTE);
        if new {
            (level, resets) = (0.0, reading.resets.map(|it| it.0));
        }
        if percent > level {
            let at = reading.at.0 - MINUTE;
            out.push((at, (percent - level) * dollars_a_point(at)));
            level = percent;
        }
    }
    out
}

/// What was spent by `now`, as far as anybody knew then.
fn spent_by(paid: &[(i64, f64)], now: i64) -> Spend {
    let known = paid.iter().filter(|(at, _)| *at <= now);
    Spend::of(known.map(|(at, dollars)| (UtcMs(*at).slot(), *dollars)))
}

/// To the last bit: `Debug` writes every `f64` so that it reads back the same.
fn bits(answer: &Option<Forecast>) -> String {
    format!("{answer:?}")
}

fn two_accounts() -> (Vec<LimitReading>, Vec<LimitReading>) {
    let length = 5 * HOUR;
    (
        history("acme", 1, T0, length, 70, 10 * MINUTE),
        history("globex", 2, T0 + 2 * HOUR, length, 70, 12 * MINUTE),
    )
}

#[test]
fn what_came_after_a_moment_changes_nothing_of_its_answer() {
    let length = 5 * HOUR;
    let (asked, other) = two_accounts();
    let zone = Zone::with_changes(-300, [(UtcMs(T0 + 40 * length), -240)]);
    let mut answered = 0;
    for nth in [30_i64, 45, 61, 66] {
        for share in [0.15, 0.5, 0.83, 0.97] {
            let now = T0 + nth * length + (share * length as f64) as i64;
            answered += usize::from(the_same_whatever_came_after(&asked, &other, &zone, now));
        }
    }
    assert!(answered >= 12, "{answered} answers");
    // And with falls, early starts and answers that say no time before the moment.
    let asked = eventful("acme", 3, T0, length, 80);
    let other = eventful("globex", 4, T0 + 2 * HOUR, length, 80);
    let one = series(&asked);
    assert!(one.windows().iter().any(|it| it.fell.is_some()));
    assert!(one.windows().iter().any(|it| it.end < it.resets));
    let mut answered = 0;
    for step in 0..60 {
        let now = T0 + 25 * length + step * 47 * MINUTE;
        answered += usize::from(the_same_whatever_came_after(&asked, &other, &zone, now));
    }
    assert!(answered >= 40, "{answered} answers");
}

/// Whether what is said at `now` comes out the same from the readings up to it, and from
/// them followed by anything at all. And whether anything was said.
fn the_same_whatever_came_after(
    asked: &[LimitReading],
    other: &[LimitReading],
    zone: &Zone,
    now: i64,
) -> bool {
    let length = 5 * HOUR;
    let full = forecast(&series(asked), &[series(other)], zone, UtcMs(now));
    // Up to the moment, and nothing after it.
    let before = |all: &[LimitReading]| -> Vec<LimitReading> {
        all.iter().filter(|it| it.at.0 <= now).cloned().collect()
    };
    let cut = forecast(
        &series(&before(asked)),
        &[series(&before(other))],
        zone,
        UtcMs(now),
    );
    // Everything after it otherwise: other levels, a fall, a window that begins early, later
    // windows, and readings that say another length, none, or another kind of limit.
    let changed = |all: &[LimitReading], seed: u64| -> Vec<LimitReading> {
        let mut dice = Dice(seed);
        let mut out = before(all);
        let account = if seed == 7 { "acme" } else { "globex" };
        out.push(reading(
            account,
            now + MINUTE,
            3.0,
            Some(now + length),
            length,
        ));
        for step in 2..400 {
            let at = now + step * 7 * MINUTE;
            let resets = now + length + (step / 30) * 3 * HOUR + 17;
            let percent = (dice.next() * 100.0).round();
            let mut one = reading(account, at, percent, Some(resets), length);
            match step % 50 {
                10 => one.length_ms = None,
                20 => one.length_ms = Some(3 * DAY),
                30 => one.kind = WindowKind::Continuous,
                40 => one.kind = WindowKind::None,
                _ => {}
            }
            out.push(one);
        }
        // The newest of all says no length, and then another kind.
        let mut unsaid = reading(account, now + 3 * DAY, 5.0, Some(now + 4 * DAY), length);
        unsaid.length_ms = None;
        let mut balance = reading(account, now + 3 * DAY + MINUTE, 5.0, None, length);
        balance.kind = WindowKind::None;
        out.extend([unsaid, balance]);
        out
    };
    let other_future = forecast(
        &series(&changed(asked, 7)),
        &[series(&changed(other, 8))],
        zone,
        UtcMs(now),
    );
    assert_eq!(bits(&full), bits(&cut), "at {now}");
    assert_eq!(bits(&full), bits(&other_future), "at {now}");
    full.is_some_and(|full| !full.answer.day_one)
}

#[test]
fn the_replay_scores_what_a_forecast_would_have_said_then() {
    let (asked, other) = two_accounts();
    let zone = Zone::fixed(60);
    let all = [series(&asked), series(&other)];
    let (moments, bytes) = replay(&all, &zone);
    assert!(moments.len() > 1_000, "{} moments", moments.len());
    assert!(bytes < 5_000_000);
    let refs: Vec<&Series> = all.iter().collect();
    for moment in moments.iter().step_by(97) {
        let history = History::new(&refs, 5 * HOUR, &zone, moment.at);
        let then = history.forecast(&refs, moment.series, &zone, moment.at);
        let then = then.unwrap();
        assert_eq!(format!("{:?}", then.answer), format!("{:?}", moment.answer));
        assert_eq!(then.at_reset.to_bits(), moment.answer.of(then.by).to_bits());
    }
}

#[test]
fn a_kept_history_holds_until_a_window_ends() {
    let length = 5 * HOUR;
    let (asked, other) = two_accounts();
    let zone = Zone::utc();
    let all = [series(&asked), series(&other)];
    let refs: Vec<&Series> = all.iter().collect();
    let made = T0 + 50 * length + length / 3;
    let history = History::new(&refs, length, &zone, UtcMs(made));
    for later in [made, made + 10 * MINUTE] {
        assert!(history.holds(&refs, UtcMs(later)));
        let kept = history.forecast(&refs, 0, &zone, UtcMs(later));
        let fresh = forecast(&all[0], &all[1..], &zone, UtcMs(later));
        assert_eq!(bits(&kept), bits(&fresh));
        assert!(kept.is_some());
    }
    // The other account's windows begin 2 hours later: one of them ended 20 minutes after.
    let after = made + HOUR;
    assert!(!history.holds(&refs, UtcMs(after)));
    assert_eq!(history.forecast(&refs, 0, &zone, UtcMs(after)), None);
    assert!(!history.holds(&refs, UtcMs(made - 1)));
}

#[test]
fn on_day_one_it_is_the_pace_with_no_range() {
    let length = 5 * HOUR;
    let readings: Vec<_> = (0..=12)
        .map(|step| {
            reading(
                "acme",
                T0 + step * 10 * MINUTE,
                step as f64 * 2.0,
                Some(T0 + length),
                length,
            )
        })
        .collect();
    let now = T0 + 2 * HOUR;
    let said = forecast(&series(&readings), &[], &Zone::utc(), UtcMs(now)).unwrap();
    assert!(said.answer.day_one);
    assert_eq!(said.by, Rule::Pace);
    assert_eq!(said.range, None);
    // 24 in 2 hours of 5.
    assert!((said.at_reset - 60.0).abs() < 1e-9, "{}", said.at_reset);
    assert_eq!(said.resets, UtcMs(T0 + length));
}

#[test]
fn nothing_is_said_in_the_first_tenth_or_outside_a_window() {
    let length = 5 * HOUR;
    let readings: Vec<_> = (0..30)
        .map(|step| {
            reading(
                "acme",
                T0 + step * 10 * MINUTE,
                5.0,
                Some(T0 + length),
                length,
            )
        })
        .collect();
    let one = series(&readings);
    let tenth = T0 + (FIRST * length as f64) as i64;
    assert_eq!(forecast(&one, &[], &Zone::utc(), UtcMs(tenth - 1)), None);
    assert!(forecast(&one, &[], &Zone::utc(), UtcMs(tenth)).is_some());
    // Before its first reading, and once it is over.
    assert_eq!(forecast(&one, &[], &Zone::utc(), UtcMs(T0 - 1)), None);
    assert_eq!(forecast(&one, &[], &Zone::utc(), UtcMs(T0 + length)), None);
}

#[test]
fn never_under_the_reading_nor_over_the_limit_unless_it_is_there() {
    let length = 5 * HOUR;
    // Windows that stopped at their middle, then one at 90 halfway: the pace says 180.
    let mut readings = vec![];
    for nth in 0..20 {
        let start = T0 + nth * length;
        let busy = nth == 19;
        for step in 0..30 {
            let at = start + step * 10 * MINUTE;
            let percent = if busy {
                (step * 6).min(90)
            } else {
                (step * 2).min(30)
            };
            readings.push(reading(
                "acme",
                at,
                percent as f64,
                Some(start + length),
                length,
            ));
        }
    }
    let now = T0 + 19 * length + length / 2;
    let said = forecast(&series(&readings), &[], &Zone::utc(), UtcMs(now)).unwrap();
    for rule in Rule::ALL {
        let value = said.answer.of(rule);
        assert!((90.0..=100.0).contains(&value), "{rule:?} said {value}");
    }
    assert_eq!(said.answer.of(Rule::Pace), 100.0);
    // Over the whole limit already: it stays where it is, and says no less.
    let over: Vec<_> = (0..30)
        .map(|step| {
            reading(
                "acme",
                T0 + 20 * length + step * 10 * MINUTE,
                104.0,
                Some(T0 + 21 * length),
                length,
            )
        })
        .collect();
    readings.extend(over);
    let now = T0 + 20 * length + length / 2;
    let said = forecast(&series(&readings), &[], &Zone::utc(), UtcMs(now)).unwrap();
    for rule in Rule::ALL {
        assert_eq!(said.answer.of(rule), 104.0, "{rule:?}");
    }
}

#[test]
fn a_limit_with_no_moment_of_reset_is_not_forecast() {
    let length = 5 * HOUR;
    let mut balance = reading("acme", T0, 40.0, None, length);
    balance.kind = WindowKind::None;
    let mut trickle = reading("acme", T0, 40.0, Some(T0 + HOUR), length);
    trickle.kind = WindowKind::Continuous;
    assert_eq!(Series::of([&balance]), None);
    assert_eq!(Series::of([&trickle]), None);
    let mut nobody_said = reading("acme", T0, 40.0, Some(T0 + length), length);
    nobody_said.length_ms = None;
    assert_eq!(Series::of([&nobody_said]), None);
    // Never said when it resets: no window to forecast.
    let undated: Vec<_> = (0..30)
        .map(|step| reading("acme", T0 + step * MINUTE, 5.0, None, length))
        .collect();
    let one = series(&undated);
    assert_eq!(
        forecast(&one, &[], &Zone::utc(), UtcMs(T0 + 20 * MINUTE)),
        None
    );
}

#[test]
fn a_kind_nobody_had_before_starts_at_the_pace_and_others_of_other_lengths_are_left_out() {
    let week = 7 * DAY;
    // This account has only a weekly limit, in its first week; the other one has a weekly
    // limit and a 5-hour one with plenty of history.
    let asked: Vec<_> = (0..48)
        .map(|step| {
            reading(
                "acme",
                T0 + step * HOUR,
                step as f64 / 2.0,
                Some(T0 + week),
                week,
            )
        })
        .collect();
    let five = history("globex", 3, T0 - 40 * 5 * HOUR, 5 * HOUR, 50, 10 * MINUTE);
    let now = T0 + 2 * DAY;
    let alone = forecast(&series(&asked), &[], &Zone::utc(), UtcMs(now));
    let with_five = forecast(&series(&asked), &[series(&five)], &Zone::utc(), UtcMs(now));
    assert_eq!(bits(&alone), bits(&with_five));
    let alone = alone.unwrap();
    assert!(alone.answer.day_one);
    assert_eq!(alone.by, Rule::Pace);
    // 23.5 in 2 days of 7.
    assert!(
        (alone.at_reset - 23.5 * 3.5).abs() < 1e-9,
        "{}",
        alone.at_reset
    );
    // The other account's weeks do count.
    let weeks = history("globex", 4, T0 - 6 * week, week, 7, HOUR);
    let with_weeks = forecast(&series(&asked), &[series(&weeks)], &Zone::utc(), UtcMs(now));
    let with_weeks = with_weeks.unwrap();
    assert!(!with_weeks.answer.day_one);
    assert!(CHOSEN_FROM.contains(&with_weeks.by), "{:?}", with_weeks.by);
    assert_eq!(with_weeks.at_reset, with_weeks.answer.of(KEPT));
    assert_eq!(with_weeks.answer.own_windows, 0);
    assert_eq!(with_weeks.answer.other_windows, 6);
}

#[test]
fn a_calendar_day_is_a_window_like_any_other() {
    // "34 of 100 prompts, resets at midnight": each day rises evenly to 60 by its end.
    let mut readings = vec![];
    for day in 0..30 {
        let start = T0 + day * DAY;
        for step in 0..=24 {
            let at = start + step * HOUR - 1;
            let used = step as f64 * 2.5;
            let mut one = reading("acme", at.max(start), 0.0, Some(start + DAY), DAY);
            one.kind = WindowKind::Calendar;
            one.amount = Amount {
                fraction: None,
                used: Some(used),
                left: None,
                total: Some(100.0),
                unit: Some(Unit::new("prompts")),
            };
            readings.push(one);
        }
    }
    let one = series(&readings);
    assert_eq!(one.length_ms(), DAY);
    let now = T0 + 29 * DAY + 12 * HOUR;
    let said = forecast(&one, &[], &Zone::fixed(-480), UtcMs(now)).unwrap();
    assert!(!said.answer.day_one);
    assert_eq!(said.resets, UtcMs(T0 + 30 * DAY));
    assert!((said.at_reset - 60.0).abs() < 1.0, "{}", said.at_reset);
    let (low, high) = said.range.unwrap();
    assert!(30.0 <= low && low <= high && high <= 100.0, "{low}..{high}");
}

#[test]
fn a_reset_said_a_little_differently_each_time_is_one_window() {
    let length = 5 * HOUR;
    let readings: Vec<_> = (0..30)
        .map(|step| {
            let jitter = if step % 2 == 0 { 412 } else { -377 };
            reading(
                "acme",
                T0 + step * 10 * MINUTE,
                step as f64,
                Some(T0 + length + jitter),
                length,
            )
        })
        .collect();
    let one = series(&readings);
    assert_eq!(one.windows().len(), 1);
    assert!((one.windows()[0].last() - 29.0).abs() < 1e-9);
}

#[test]
fn a_limit_given_back_early_is_believed_once_it_stays_low() {
    let length = 7 * DAY;
    let resets = T0 + length;
    let mut readings = vec![];
    for step in 0..48 {
        readings.push(reading(
            "acme",
            T0 + step * HOUR,
            step as f64,
            Some(resets),
            length,
        ));
    }
    // A late answer, lower by less than 2, is noise; then it falls to 3 for good.
    readings.push(reading("acme", T0 + 48 * HOUR, 46.0, Some(resets), length));
    for step in 49..60 {
        readings.push(reading("acme", T0 + step * HOUR, 3.0, Some(resets), length));
    }
    let one = series(&readings);
    let window = &one.windows()[0];
    assert_eq!(window.level(T0 + 48 * HOUR), Some(47.0));
    assert_eq!(window.level(T0 + 49 * HOUR + 1), Some(47.0));
    assert_eq!(window.fell, Some(T0 + 50 * HOUR));
    assert_eq!(window.level(T0 + 50 * HOUR), Some(3.0));
}

#[test]
fn one_stray_reading_ends_nothing_and_two_that_agree_begin_the_next_window() {
    let length = 5 * HOUR;
    let resets = T0 + length;
    let steady = |until: i64| -> Vec<LimitReading> {
        (0..until)
            .map(|step| {
                let at = T0 + step * 10 * MINUTE;
                reading("acme", at, step as f64, Some(resets), length)
            })
            .collect()
    };
    // One reading of a window that would reset three hours after this one, mid-window.
    let begun = T0 + 2 * HOUR + 5 * MINUTE;
    let mut readings = steady(30);
    readings.push(reading("acme", begun, 1.0, Some(resets + 3 * HOUR), length));
    let one = series(&readings);
    assert_eq!(one.windows().len(), 1);
    assert_eq!(one.windows()[0].end, resets);
    assert!((one.windows()[0].last() - 29.0).abs() < 1e-9);
    // Two of them, with a reading of this window between: still a stray.
    readings.push(reading(
        "acme",
        begun + 3 * MINUTE,
        13.0,
        Some(resets),
        length,
    ));
    readings.push(reading(
        "acme",
        begun + 11 * MINUTE,
        2.0,
        Some(resets + 3 * HOUR),
        length,
    ));
    assert_eq!(series(&readings).windows().len(), 1);
    // Readings that agree for ten minutes: the next window began, from when it was sure. More
    // than half a window after this one began, or it would be this one said differently.
    let begun = T0 + 3 * HOUR + 5 * MINUTE;
    let next = begun + length;
    let mut early = steady(19);
    for step in 0..12 {
        let at = begun + step * 6 * MINUTE;
        early.push(reading(
            "acme",
            at,
            step as f64,
            Some(next + step * 7),
            length,
        ));
    }
    let two = series(&early);
    assert_eq!(two.windows().len(), 2);
    let (first, second) = (&two.windows()[0], &two.windows()[1]);
    let sure = begun + 12 * MINUTE;
    assert_eq!(first.end, sure);
    assert!((first.last() - 18.0).abs() < 1e-9);
    assert_eq!((second.first(), second.resets), (sure, next));
    // The highest that the window's readings said by then.
    assert_eq!(second.level(sure), Some(2.0));
    // Until then, the first one was open, and a forecast said so then as now.
    let cut: Vec<_> = early.iter().filter(|it| it.at.0 < sure).cloned().collect();
    assert_eq!(series(&cut).windows().len(), 1);
    for at in [begun + MINUTE, sure - 1] {
        let then = forecast(&series(&cut), &[], &Zone::utc(), UtcMs(at));
        let now = forecast(&two, &[], &Zone::utc(), UtcMs(at));
        assert_eq!(bits(&then), bits(&now));
    }
}

#[test]
fn a_reading_that_does_not_say_its_length_has_the_one_said_before() {
    let length = 5 * HOUR;
    let mut readings: Vec<_> = (0..30)
        .map(|step| {
            let at = T0 + step * 10 * MINUTE;
            reading("acme", at, step as f64, Some(T0 + length), length)
        })
        .collect();
    let whole = series(&readings);
    // Later: one that says no length, then a limit of another kind.
    let mut unsaid = reading(
        "acme",
        T0 + 5 * HOUR + MINUTE,
        3.0,
        Some(T0 + 10 * HOUR),
        length,
    );
    unsaid.length_ms = None;
    let mut trickle = reading("acme", T0 + 5 * HOUR + 2 * MINUTE, 4.0, None, length);
    trickle.kind = WindowKind::Continuous;
    readings.extend([unsaid, trickle]);
    let later = series(&readings);
    assert_eq!(later.windows()[0], whole.windows()[0]);
    assert_eq!(later.windows()[1].length_ms, length);
    assert_eq!(later.length_ms(), length);
    // Before anybody said one, a reading places no window.
    let mut first = reading("acme", T0 - HOUR, 9.0, Some(T0 + 4 * HOUR), length);
    first.length_ms = None;
    readings.push(first);
    assert_eq!(series(&readings).windows()[0], whole.windows()[0]);
}

#[test]
fn a_kept_history_answers_only_of_the_series_it_was_made_of() {
    let length = 5 * HOUR;
    let (asked, other) = two_accounts();
    // Begins much later: an account that appeared mid-history.
    let third = history("initech", 5, T0 + 30 * length, length, 30, 15 * MINUTE);
    let zone = Zone::utc();
    let (a, b, c) = (series(&asked), series(&other), series(&third));
    let now = UtcMs(T0 + 50 * length + length / 3);
    let made = History::new(&[&a, &b], length, &zone, now);
    assert!(made.holds(&[&a, &b], now));
    assert!(made.forecast(&[&a, &b], 0, &zone, now).is_some());
    // More series than it was made of, the same in another order, fewer, others.
    for given in [vec![&a, &b, &c], vec![&b, &a], vec![&a], vec![&a, &c]] {
        assert!(!made.holds(&given, now));
        for asked in 0..given.len() {
            assert_eq!(made.forecast(&given, asked, &zone, now), None);
        }
    }
    let mut taken = History::new(&[&a, &b], length, &zone, now);
    assert!(!taken.update(&[&a, &b, &c], &zone, now));
    assert!(!taken.update(&[&b, &a], &zone, now));
    assert!(!taken.update(&[&a, &b], &zone, UtcMs(now.0 - 1)));
    assert!(taken.update(&[&a, &b], &zone, now));
    // Of a window of another length: nothing.
    let week = series(&history("acme", 6, T0, 7 * DAY, 30, HOUR));
    let weekly = History::new(&[&week], 7 * DAY, &zone, now);
    assert!(weekly.forecast(&[&week], 0, &zone, now).is_some());
    assert_eq!(
        History::new(&[&week], length, &zone, now).forecast(&[&week], 0, &zone, now),
        None
    );
}

#[test]
fn a_history_taken_on_says_what_one_made_then_says() {
    a_history_taken_on_says_the_same(false);
    a_history_taken_on_says_the_same(true);
}

fn a_history_taken_on_says_the_same(with_spend: bool) {
    let length = 5 * HOUR;
    let (asked, other) = two_accounts();
    let zone = Zone::fixed(60);
    let (paid_asked, paid_other) = (paid(&asked, |_| 0.5), paid(&other, |_| 2.0));
    // As a daemon has them: only what was read, and spent, by then.
    let by = |now: i64| -> [Series; 2] {
        let before = |all: &[LimitReading], paid: &[(i64, f64)]| -> Series {
            let read: Vec<LimitReading> = all.iter().filter(|it| it.at.0 <= now).cloned().collect();
            match with_spend {
                true => series(&read).with_spend(spent_by(paid, now)),
                false => series(&read),
            }
        };
        [before(&asked, &paid_asked), before(&other, &paid_other)]
    };
    let made = T0 + 20 * length;
    let then = by(made);
    let mut kept = History::new(&[&then[0], &then[1]], length, &zone, UtcMs(made));
    let mut answered = 0;
    for step in 1..=30 {
        let now = made + step * 2 * HOUR + 17 * MINUTE;
        let all = by(now);
        let refs = [&all[0], &all[1]];
        assert!(kept.update(&refs, &zone, UtcMs(now)), "at {step}");
        let fresh = History::new(&refs, length, &zone, UtcMs(now));
        let said = kept.forecast(&refs, 0, &zone, UtcMs(now));
        assert_eq!(
            bits(&said),
            bits(&fresh.forecast(&refs, 0, &zone, UtcMs(now)))
        );
        assert_eq!(kept.bytes(), fresh.bytes());
        answered += usize::from(said.is_some());
        if let (true, Some(said)) = (with_spend, &said) {
            assert!(
                said.answer.rate.is_some(),
                "at {step}: {:?}",
                said.answer.instead
            );
        }
    }
    assert!(answered >= 20, "{answered} answers");
}

#[test]
fn spending_counts_once_its_quarter_hour_is_over() {
    let slot = |minute: i64| UtcMs(T0 + minute * MINUTE).slot();
    let spend = Spend::of([
        (slot(20), 2.0),
        (slot(1), 1.0),
        (slot(14), 0.5),
        (slot(40), f64::NAN),
        (slot(41), -3.0),
    ]);
    // The same, given in another order.
    assert_eq!(
        spend,
        Spend::of([(slot(14), 0.5), (slot(20), 2.0), (slot(1), 1.0)])
    );
    assert_eq!(spend.by(T0 + 14 * MINUTE), 0.0);
    assert_eq!(spend.by(T0 + 15 * MINUTE), 1.5);
    assert_eq!(spend.by(T0 + 29 * MINUTE), 1.5);
    assert_eq!(spend.by(T0 + 30 * MINUTE), 3.5);
    assert_eq!(spend.by(T0 + DAY), 3.5);
    assert_eq!(spend.between(T0 + 15 * MINUTE, T0 + DAY), 2.0);
}

#[test]
fn what_was_spent_after_a_moment_changes_nothing_of_its_answer() {
    let length = 5 * HOUR;
    let (asked, other) = two_accounts();
    let (paid_asked, paid_other) = (paid(&asked, |_| 0.5), paid(&other, |_| 2.0));
    let zone = Zone::fixed(-300);
    let mut answered = 0;
    for nth in [30_i64, 45, 61, 66] {
        for share in [0.15, 0.5, 0.83, 0.97] {
            let now = T0 + nth * length + (share * length as f64) as i64;
            let with = |paid_asked: &[(i64, f64)], paid_other: &[(i64, f64)]| {
                let asked = series(&asked).with_spend(spent_by(paid_asked, i64::MAX));
                let other = series(&other).with_spend(spent_by(paid_other, i64::MAX));
                forecast(&asked, &[other], &zone, UtcMs(now))
            };
            let full = with(&paid_asked, &paid_other);
            // Only what was spent by then, and that followed by anything at all.
            let before = |paid: &[(i64, f64)]| -> Vec<(i64, f64)> {
                paid.iter().filter(|it| it.0 <= now).copied().collect()
            };
            let cut = with(&before(&paid_asked), &before(&paid_other));
            let mut dice = Dice(nth as u64);
            let mut changed = before(&paid_asked);
            changed.extend((1..300).map(|step| (now + step * 3 * MINUTE, dice.next() * 50.0)));
            let other_future = with(&changed, &before(&paid_other));
            assert_eq!(bits(&full), bits(&cut), "at {now}");
            assert_eq!(bits(&full), bits(&other_future), "at {now}");
            answered += usize::from(full.is_some_and(|it| it.answer.rate.is_some()));
        }
    }
    assert!(answered >= 12, "{answered} answers");
}

#[test]
fn a_limit_made_twice_as_large_is_followed_by_what_was_spent() {
    // What is spent in each window is as it always was; from window 80 on, a dollar buys half
    // as many points.
    let length = 5 * HOUR;
    let change = T0 + 80 * length;
    let points_a_dollar = |at: i64| if at < change { 1.0 } else { 0.5 };
    let mut dice = Dice(21);
    let (mut readings, mut paid) = (vec![], vec![]);
    for nth in 0..100 {
        let start = T0 + nth * length;
        let busy = 0.3 + dice.next() * 0.7;
        let (mut points, mut at) = (0.0, start + 5 * MINUTE);
        while at < start + length {
            if dice.next() < busy {
                let dollars = dice.next() * 6.0;
                paid.push((at - MINUTE, dollars));
                points += dollars * points_a_dollar(at);
            }
            let percent = f64::min(points, 100.0).round();
            readings.push(reading("acme", at, percent, Some(start + length), length));
            at += 10 * MINUTE;
        }
    }
    let spent = series(&readings).with_spend(spent_by(&paid, i64::MAX));
    let (moments, _) = replay(&[spent], &Zone::utc());
    let after: Vec<_> = moments
        .iter()
        .filter(|it| it.resets.0 > change + length && it.resets.0 <= change + 10 * length)
        .collect();
    assert!(after.len() > 60, "{}", after.len());
    let signed = |rule: Rule| {
        let sum: f64 = after.iter().map(|it| it.answer.of(rule) - it.truth).sum();
        sum / after.len() as f64
    };
    let (points, spend) = (signed(Rule::PastAndRecent), signed(Rule::SpendAndRecent));
    assert!(
        points > 4.0 && spend.abs() < points / 3.0,
        "{spend} {points}"
    );
    assert!(after.iter().all(|it| it.answer.instead.is_none()));
}

#[test]
fn without_spending_the_spend_rules_say_what_the_points_rules_say() {
    let length = 5 * HOUR;
    let (asked, other) = two_accounts();
    let now = UtcMs(T0 + 50 * length + length / 2);
    let zone = Zone::utc();
    let answer = forecast(&series(&asked), &[series(&other)], &zone, now)
        .unwrap()
        .answer;
    assert_eq!(answer.instead, Some(Instead::NoSpend));
    assert_eq!(answer.rate, None);
    assert_eq!(answer.of(Rule::Spend), answer.of(Rule::Past));
    assert_eq!(
        answer.of(Rule::SpendAndRecent),
        answer.of(Rule::PastAndRecent)
    );
    // A level that rose with nothing spent: used where it is not seen.
    let nothing = series(&asked).with_spend(Spend::of([]));
    let answers = (0..40).filter_map(|step| {
        let at = UtcMs(T0 + 40 * length + step * 37 * MINUTE);
        forecast(&nothing, &[series(&other)], &zone, at)
    });
    let unseen = answers
        .filter(|it| it.answer.instead == Some(Instead::Unseen))
        .inspect(|it| assert_eq!(it.answer.of(Rule::Spend), it.answer.of(Rule::Past)))
        .count();
    assert!(unseen > 10, "{unseen}");
}

#[test]
fn spending_heard_late_wants_a_new_history() {
    let length = 5 * HOUR;
    let (asked, _) = two_accounts();
    let paid = paid(&asked, |_| 1.0);
    let zone = Zone::utc();
    let now = T0 + 50 * length + length / 3;
    let one = series(&asked).with_spend(spent_by(&paid, now));
    let history = History::new(&[&one], length, &zone, UtcMs(now));
    assert!(history.holds(&[&one], UtcMs(now)));
    // In the quarter hour still going on: nothing that it went by changed.
    let mut later = paid.clone();
    later.push((now - 1, 5.0));
    assert_ne!(now % (15 * MINUTE), 0);
    let going_on = series(&asked).with_spend(spent_by(&later, now));
    assert!(history.holds(&[&going_on], UtcMs(now)));
    // In one that was over before it was made.
    later.push((now - HOUR, 5.0));
    let late = series(&asked).with_spend(spent_by(&later, now));
    assert!(!history.holds(&[&late], UtcMs(now)));
}

#[test]
fn twice_the_history_takes_twice_the_work_and_no_more() {
    let length = 5 * HOUR;
    let work = |windows: usize| -> usize {
        let one = series(&history("acme", 9, T0, length, windows, 30 * MINUTE));
        crate::weighed(&[one], &Zone::utc())
    };
    // Once there are more windows than an answer looks at, each 400 more take as much more
    // work as the 400 before them: before, it was 5/3 as much each time.
    let (one, two, three) = (work(400), work(800), work(1200));
    let (before, after) = (two - one, three - two);
    assert!(after as f64 <= 1.05 * before as f64, "{before} {after}");
}

#[test]
fn what_a_history_holds_stops_growing() {
    let length = 5 * HOUR;
    let zone = Zone::utc();
    let held = |windows: usize| -> usize {
        let one = series(&history("acme", 9, T0, length, windows, 30 * MINUTE));
        let now = UtcMs(one.last_heard().unwrap());
        History::new(&[&one], length, &zone, now).bytes()
    };
    // Past what an answer looks at, only the newest window's records may differ in number.
    let (some, twice) = (held(400), held(800));
    let one_window = 11 * size_of::<crate::table::Record>();
    assert!(some.abs_diff(twice) <= one_window, "{some} {twice}");
    assert!(held(100) < some);
}

/// For whoever weighs a rebuild: `cargo test --release -p pacer-forecast -- --ignored
/// --nocapture`. Six accounts that each use a 5-hour limit around the clock for two years.
#[test]
#[ignore = "a measure, not a test"]
#[allow(clippy::disallowed_methods)] // how long it takes, and nothing of the time of day
fn two_years_of_history_at_its_heaviest() {
    use std::time::Instant;
    let length = 5 * HOUR;
    let windows = (2 * 365 * DAY / length) as usize;
    let all: Vec<Series> = (0..6)
        .map(|nth| {
            let account = format!("acme-{nth}");
            series(&history(
                &account,
                nth,
                T0 + nth as i64 * HOUR,
                length,
                windows,
                10 * MINUTE,
            ))
        })
        .collect();
    let refs: Vec<&Series> = all.iter().collect();
    let zone = Zone::fixed(60);
    // Within the last window of the account asked about.
    let now = UtcMs(all[0].last_heard().unwrap() - 2 * HOUR);
    let watch = Instant::now();
    let made = History::new(&refs, length, &zone, UtcMs(now.0 - DAY));
    let rebuild = watch.elapsed();
    let mut kept = made;
    let watch = Instant::now();
    assert!(kept.update(&refs, &zone, now));
    let day = watch.elapsed();
    let watch = Instant::now();
    let said = kept.forecast(&refs, 0, &zone, now);
    let answer = watch.elapsed();
    assert!(said.is_some());
    println!(
        "{} windows: rebuilt in {rebuild:?}, taken on by a day in {day:?}, answered in \
         {answer:?}; {} kB",
        windows * 6,
        kept.bytes() / 1000
    );
}

#[test]
fn a_window_nobody_read_at_its_end_is_marked_so() {
    let length = 5 * HOUR;
    let mut readings = vec![];
    for nth in 0..20 {
        let start = T0 + nth * length;
        // The eleventh was last read halfway.
        let steps = if nth == 10 { 15 } else { 30 };
        for step in 0..steps {
            let at = start + step * 10 * MINUTE;
            readings.push(reading(
                "acme",
                at,
                step as f64,
                Some(start + length),
                length,
            ));
        }
    }
    let (moments, _) = replay(&[series(&readings)], &Zone::utc());
    let unread: Vec<_> = moments.iter().filter(|it| it.unread_end).collect();
    assert!(!unread.is_empty());
    assert!(unread.iter().all(|it| it.resets == UtcMs(T0 + 11 * length)));
    assert!(moments.iter().all(|it| !it.fell_later));
}

#[test]
fn one_who_took_to_using_up_each_window_is_told_so_by_the_record() {
    // For sixty windows usage rose evenly to somewhere between 20 and 60; then each window
    // was used up from seven tenths on.
    let length = 5 * HOUR;
    let mut dice = Dice(11);
    let mut readings = vec![];
    for nth in 0..110 {
        let start = T0 + nth * length;
        let end = 20.0 + dice.next() * 40.0;
        for step in 0..30 {
            let share = f64::from(step) / 30.0;
            let percent = if nth >= 60 && share >= 0.7 {
                100.0
            } else {
                end * share
            };
            let at = start + i64::from(step) * 10 * MINUTE;
            readings.push(reading(
                "acme",
                at,
                percent.round(),
                Some(start + length),
                length,
            ));
        }
    }
    let (moments, _) = replay(&[series(&readings)], &Zone::utc());
    let late: Vec<&crate::Moment> = moments
        .iter()
        .filter(|it| it.answer.own_windows >= 75 && it.share < 0.7)
        .collect();
    assert!(late.len() > 100, "{}", late.len());
    let miss = |rule: Rule| {
        let sum: f64 = late
            .iter()
            .map(|it| (it.answer.of(rule) - it.truth).abs())
            .sum();
        sum / late.len() as f64
    };
    assert!(
        miss(Rule::Chosen) < miss(Rule::PastAndRecent) / 2.0,
        "{} {}",
        miss(Rule::Chosen),
        miss(Rule::PastAndRecent)
    );
    let by_last = late
        .iter()
        .filter(|it| it.answer.chosen == Rule::Last)
        .count();
    assert!(by_last * 2 > late.len(), "{by_last} of {}", late.len());
}

#[test]
fn four_in_five_moments_are_within_their_range() {
    let (asked, other) = two_accounts();
    let all = [series(&asked), series(&other)];
    let (moments, _) = replay(&all, &Zone::utc());
    let given: Vec<_> = moments
        .iter()
        .filter_map(|it| Some((it.answer.range(KEPT)?, it.truth)))
        .collect();
    assert!(given.len() > 500, "{}", given.len());
    let held = given
        .iter()
        .filter(|((low, high), truth)| (low - 1e-9..=high + 1e-9).contains(truth))
        .count();
    let share = held as f64 / given.len() as f64;
    assert!((0.75..=0.85).contains(&share), "{share}");
}
