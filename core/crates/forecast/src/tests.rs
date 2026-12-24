use pacer_domain::{
    AccountId, Amount, Extras, LimitReading, LimitScope, ProviderId, SessionId, SourceId, Unit,
    UtcMs, WindowId, WindowKind, WriterId, Zone,
};

use crate::{
    Besides, CHOSEN_FROM, FIRST, Family, Forecast, Foreign, History, KEPT, Rule, Series, Spend,
    Spent, Value, forecast, replay, replay_at, replay_with,
};

/// What is shown of a forecast, by its record.
mod shown;

pub(crate) const MINUTE: i64 = 60_000;
pub(crate) const HOUR: i64 = 60 * MINUTE;
pub(crate) const DAY: i64 = 24 * HOUR;
/// Midnight, UTC.
pub(crate) const T0: i64 = 1_796_342_400_000;

pub(crate) fn reading(
    account: &str,
    at: i64,
    percent: f64,
    resets: Option<i64>,
    length: i64,
) -> LimitReading {
    LimitReading {
        provider: ProviderId::new("claude-code"),
        writer: WriterId::new("w1"),
        other_writers: vec![],
        at: UtcMs(at),
        undated: false,
        source: SourceId::new("statusline"),
        account: Some(AccountId::in_realm("anthropic", account)),
        linked: false,
        // What a session's answer carried: nobody asked for it ([`LimitReading::is_asked`]).
        session: Some(SessionId::new("a session")),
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
        // A session's, in whole percents and a point low: a level two points over it is the same.
        low_by: Some(0.01),
        starts: None,
        resets: resets.map(UtcMs),
        at_end: vec![],
        refusing: None,
        binding: None,
        severity: None,
        extras: Extras::default(),
    }
}

/// As Pacer's own question to the server has it: the level of its moment, in whole percents.
pub(crate) fn polled(
    account: &str,
    at: i64,
    percent: f64,
    resets: Option<i64>,
    length: i64,
) -> LimitReading {
    LimitReading {
        source: SourceId::new("usage-endpoint"),
        session: None,
        low_by: None,
        ..reading(account, at, percent, resets, length)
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
/// was due to end, and so begin later than the others. Some readings are polls: a fall that a
/// poll tells, and a session's late answer from before it.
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
        let (mut level, mut given_back): (f64, bool) = (0.0, false);
        let mut at = start + (dice.next() * every as f64) as i64;
        while at < until {
            if dice.next() < busy {
                level += dice.next() * 4.0;
            }
            let before = level.min(100.0).round();
            let fell = falls && at >= start + length * 6 / 10 && !given_back;
            given_back |= fell;
            if falls && at >= start + length * 6 / 10 {
                level = 1.0;
            }
            let jitter = (dice.next() * 1_000.0) as i64 - 500;
            let percent = level.min(100.0).round();
            let told = match fell || dice.next() < 0.25 {
                true => polled,
                false => reading,
            };
            out.push(told(account, at, percent, Some(resets + jitter), length));
            if fell {
                let late = reading(account, at + MINUTE, before, Some(resets), length);
                out.push(late);
            }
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

pub(crate) fn series(readings: &[LimitReading]) -> Series {
    Series::of(readings).unwrap()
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
    // A late answer, lower by less than 2, is noise; then it falls by 4 for good: no further
    // than a late answer can be, so it is believed once it stays low.
    let mut near = readings.clone();
    near.push(reading("acme", T0 + 48 * HOUR, 46.0, Some(resets), length));
    for step in 49..60 {
        near.push(reading(
            "acme",
            T0 + step * HOUR,
            43.0,
            Some(resets),
            length,
        ));
    }
    let one = series(&near);
    let window = &one.windows()[0];
    assert_eq!(window.level(T0 + 48 * HOUR), Some(47.0));
    assert_eq!(window.level(T0 + 49 * HOUR + 1), Some(47.0));
    assert_eq!(window.fell, Some(T0 + 50 * HOUR));
    assert_eq!(window.level(T0 + 50 * HOUR), Some(43.0));

    // To 3: under every level of the twenty minutes before by more than any answer that came
    // late, so it fell, at once.
    let mut far = readings.clone();
    far.push(reading("acme", T0 + 49 * HOUR, 3.0, Some(resets), length));
    let one = series(&far);
    assert_eq!(one.windows()[0].fell, Some(T0 + 49 * HOUR));
    assert_eq!(one.windows()[0].level(T0 + 49 * HOUR), Some(3.0));
    // Not where it fell within those twenty minutes to near what is said now.
    let poll = polled(
        "acme",
        T0 + 49 * HOUR - 15 * MINUTE,
        6.0,
        Some(resets),
        length,
    );
    far.insert(far.len() - 1, poll);
    let one = series(&far);
    assert_eq!(one.windows()[0].fell, Some(T0 + 49 * HOUR - 15 * MINUTE));
    assert_eq!(one.windows()[0].level(T0 + 49 * HOUR), Some(6.0));

    // Asked for, a reading is the level of its moment: lower by more than a point is a fall at
    // once, by a point the same level. For ten minutes a session's answer as high as before it
    // is from before it, and left out; what sessions say after the fall is kept.
    let minutes = |minutes: i64| T0 + 48 * HOUR + minutes * MINUTE;
    let asked = |at: i64, percent: f64| polled("acme", at, percent, Some(resets), length);
    let mut told = readings.clone();
    told.push(asked(minutes(0), 46.0));
    told.push(asked(minutes(30), 40.0));
    told.push(reading("acme", minutes(31), 47.0, Some(resets), length));
    told.push(reading("acme", minutes(33), 41.0, Some(resets), length));
    let one = series(&told);
    let window = &one.windows()[0];
    assert_eq!(window.level(minutes(0)), Some(47.0));
    assert_eq!(window.level(minutes(30)), Some(40.0));
    assert_eq!(window.level(minutes(31)), Some(40.0));
    assert_eq!(window.level(minutes(33)), Some(41.0));
    assert_eq!(window.fell, Some(minutes(30)));
    // Two points under: a fall when the server is asked, the same level when a session says it.
    let mut under = readings.clone();
    under.push(asked(minutes(0), 45.0));
    assert_eq!(series(&under).windows()[0].level(minutes(0)), Some(45.0));
    let mut under = readings;
    under.push(reading("acme", minutes(0), 45.0, Some(resets), length));
    assert_eq!(series(&under).windows()[0].level(minutes(0)), Some(47.0));
}

/// After a fall, a session's level well above the one before it is a real climb, and a fall that
/// sessions alone said also has its late answers left out.
#[test]
fn a_window_follows_a_climb_after_a_fall_and_waits_out_late_answers_of_one_sessions_said() {
    let length = 5 * HOUR;
    let resets = T0 + 6 * HOUR;
    let at = |minute: i64| T0 + HOUR + minute * MINUTE;
    let session = |minute, percent| reading("acme", at(minute), percent, Some(resets), length);
    let poll = |minute, percent| polled("acme", at(minute), percent, Some(resets), length);
    let mut told = vec![session(1, 64.0), poll(2, 61.0)];
    for (minute, percent) in [(3, 62.0), (4, 63.0), (5, 64.0), (6, 66.0)] {
        told.push(session(minute, percent));
    }
    for (minute, percent) in [(7, 68.0), (8, 70.0), (9, 72.0)] {
        told.push(session(minute, percent));
    }
    let one = series(&told);
    let window = &one.windows()[0];
    assert_eq!(window.level(at(6)), Some(61.0));
    assert_eq!(window.level(at(7)), Some(68.0));
    assert_eq!(window.level(at(9)), Some(72.0));

    let told = [
        session(1, 98.0),
        session(26, 98.0),
        session(27, 30.0),
        session(28, 98.0),
        session(29, 30.5),
        session(30, 31.0),
    ];
    let one = series(&told);
    let window = &one.windows()[0];
    assert_eq!(window.level(at(27)), Some(30.0));
    assert_eq!(window.level(at(28)), Some(30.0));
    assert_eq!(window.level(at(29)), Some(30.5));
    assert_eq!(window.level(at(30)), Some(31.0));
}

/// The forecasts' windows have the level the gate believes, from the same readings: one rule of
/// what is the same level, what is a fall and what came late, from `pacer_domain::gate`.
#[test]
fn a_window_has_the_level_that_the_gate_believes() {
    use pacer_domain::gate::{Reading, Told, believe};
    let length = 5 * HOUR;
    let resets = T0 + length;
    let at = |minute: i64| T0 + HOUR + minute * MINUTE;
    let session = |minute, percent| reading("acme", at(minute), percent, Some(resets), length);
    let poll = |minute, percent| polled("acme", at(minute), percent, Some(resets), length);
    let unnamed = |minute, percent| LimitReading {
        session: None,
        ..session(minute, percent)
    };
    let cases: Vec<(&str, Vec<LimitReading>)> = vec![
        (
            "a poll two points under",
            vec![session(0, 50.0), poll(1, 48.0)],
        ),
        ("a session two under", vec![poll(0, 50.0), session(1, 48.0)]),
        (
            "half given back, and a late answer",
            vec![
                poll(0, 97.0),
                poll(1, 50.0),
                session(2, 98.0),
                session(3, 51.0),
            ],
        ),
        (
            "an answer that names no session is no poll",
            vec![poll(0, 97.0), unnamed(1, 50.0), unnamed(2, 50.0)],
        ),
        (
            "further under than any late answer",
            vec![session(0, 90.0), session(21, 91.0), session(22, 20.0)],
        ),
        (
            "a late answer after the sessions that said the fall",
            vec![
                poll(0, 98.0),
                poll(1, 50.0),
                session(2, 53.0),
                session(4, 56.0),
                session(5, 50.0),
            ],
        ),
    ];
    for (what, readings) in cases {
        let told = readings.iter().map(|it| Told {
            who: it.source.to_string(),
            reading: Reading {
                at: it.at,
                percent: it.amount.used_fraction().unwrap() * 100.0,
                resets: it.resets,
            },
            undated: it.undated,
            asked: it.is_asked(),
            by_at_most: it.by_at_most(),
        });
        let gate = believe(told, length).last().map(|it| it.percent);
        let window = series(&readings).windows().last().map(|it| it.last());
        assert_eq!(window, gate, "{what}");
    }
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
    let length = 5 * HOUR;
    let (asked, other) = two_accounts();
    taken_on_and_made(&asked, &other);
    // And of limits given back early, which is known only later.
    let asked = eventful("acme", 3, T0, length, 80);
    let other = eventful("globex", 4, T0 + 2 * HOUR, length, 80);
    taken_on_and_made(&asked, &other);
}

fn taken_on_and_made(asked: &[LimitReading], other: &[LimitReading]) {
    taken_on_and_made_with(asked, other, &Besides::default());
}

fn taken_on_and_made_with(asked: &[LimitReading], other: &[LimitReading], besides: &Besides) {
    let length = 5 * HOUR;
    let zone = Zone::fixed(60);
    // As a daemon has them: only what was read by then.
    let by = |now: i64| -> [Series; 2] {
        let before = |all: &[LimitReading]| -> Vec<LimitReading> {
            all.iter().filter(|it| it.at.0 <= now).cloned().collect()
        };
        [series(&before(asked)), series(&before(other))]
    };
    let made = T0 + 20 * length;
    let then = by(made);
    let mut kept = History::new_with(&[&then[0], &then[1]], length, &zone, UtcMs(made), besides);
    let mut answered = 0;
    for step in 1..=30 {
        let now = made + step * 2 * HOUR + 17 * MINUTE;
        let all = by(now);
        let refs = [&all[0], &all[1]];
        assert!(kept.update(&refs, &zone, UtcMs(now)), "at {step}");
        let fresh = History::new_with(&refs, length, &zone, UtcMs(now), besides);
        let said = kept.forecast(&refs, 0, &zone, UtcMs(now));
        assert_eq!(
            bits(&said),
            bits(&fresh.forecast(&refs, 0, &zone, UtcMs(now)))
        );
        assert_eq!(kept.bytes(), fresh.bytes());
        answered += usize::from(said.is_some());
    }
    assert!(answered >= 20, "{answered} answers");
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

/// For whoever weighs what was spent: `cargo test --release -p pacer-forecast -- --ignored
/// --nocapture`. Six accounts that each use a weekly limit for two years, and spend in eight
/// hours of every day.
#[test]
#[ignore = "a measure, not a test"]
#[allow(clippy::disallowed_methods)] // how long it takes, and nothing of the time of day
fn two_years_of_a_weekly_limit_and_what_was_spent() {
    use std::time::Instant;
    let length = 7 * DAY;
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
                2 * HOUR,
            ))
        })
        .collect();
    let refs: Vec<&Series> = all.iter().collect();
    let zone = Zone::fixed(60);
    let accounts: Vec<AccountId> = (0..6)
        .map(|nth| AccountId::in_realm("anthropic", &format!("acme-{nth}")))
        .collect();
    let spend = accounts
        .iter()
        .map(|account| (account.clone(), spent(0, 2 * 365, 9..17, "claude-opus-4")));
    let besides = Besides {
        accounts: accounts.iter().cloned().map(Some).collect(),
        spend: Spend::new(spend),
        ..Besides::default()
    };
    let watch = Instant::now();
    let (moments, _) = replay_with(&all, &zone, &besides);
    let replayed = watch.elapsed();
    let now = UtcMs(all[0].last_heard().unwrap() - 2 * DAY);
    let watch = Instant::now();
    let made = History::new_with(&refs, length, &zone, UtcMs(now.0 - DAY), &besides);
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
        "{} windows: replayed in {replayed:?}, {:.3} ms an answer ({} answers); rebuilt in \
         {rebuild:?}, taken on by a day in {day:?}, answered in {answer:?}; {} kB",
        windows * 6,
        replayed.as_secs_f64() * 1000.0 / moments.len().max(1) as f64,
        moments.len(),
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

/// When each of `all` was stored: most as they were heard, a fifth up to 50 minutes later.
/// And a twentieth have a twin heard at the same moment that says a little more.
fn stored_late(all: &[LimitReading], seed: u64) -> Vec<(i64, LimitReading)> {
    let mut dice = Dice(seed);
    let mut out = vec![];
    for one in all {
        let mut put = |reading: LimitReading, dice: &mut Dice| {
            let late = if dice.next() < 0.2 {
                (dice.next() * 50.0 * MINUTE as f64) as i64
            } else {
                0
            };
            out.push((reading.at.0 + late, reading));
        };
        if dice.next() < 0.05 {
            let mut twin = one.clone();
            let more = one.amount.used_fraction().unwrap() + 0.01;
            twin.amount = Amount::share(more.min(1.0));
            twin.resets = one.resets.map(|resets| UtcMs(resets.0 + 3));
            put(twin, &mut dice);
        }
        put(one.clone(), &mut dice);
    }
    out
}

/// What was stored by `now`, heard from `since` on.
fn stored_by(stored: &[(i64, LimitReading)], now: i64, since: i64) -> Vec<LimitReading> {
    let by = stored
        .iter()
        .filter(|(when, it)| *when <= now && it.at.0 >= since);
    by.map(|(_, it)| it.clone()).collect()
}

/// As a daemon keeps them: each series read again from an hour back whenever something is
/// stored, and forgetting what was heard before then, with a history taken on to where nothing
/// can come late any more. Readings are stored up to 50 minutes after they were heard, some
/// two at one moment, the moment of reset jitters, windows end between one time and the
/// next, and one account began long after the others. An ask of now takes a copy on to it,
/// and says what one made of everything at now says.
#[test]
fn a_series_taken_on_and_forgetting_says_what_one_made_of_everything_says() {
    let length = 5 * HOUR;
    let stored = [
        stored_late(&eventful("acme", 11, T0, length, 70), 21),
        stored_late(
            &history("globex", 12, T0 + 2 * HOUR, length, 70, 12 * MINUTE),
            22,
        ),
        stored_late(
            &history("initech", 13, T0 + 30 * length, length, 38, 15 * MINUTE),
            23,
        ),
    ];
    let zone = Zone::fixed(60);
    let settled = |now: i64| now - HOUR;
    let start = T0 + 31 * length;
    let mut kept: Vec<Series> = stored
        .iter()
        .map(|one| Series::of_keeping(stored_by(one, start, i64::MIN), UtcMs(settled(start))))
        .map(Option::unwrap)
        .collect();
    let refs: Vec<&Series> = kept.iter().collect();
    let mut history = History::new(&refs, length, &zone, UtcMs(settled(start)));
    let (mut now, mut step, mut checked, mut said) = (start, 0, 0, 0);
    while now < T0 + 68 * length {
        let since = settled(now);
        now += 37 * MINUTE;
        for (series, one) in kept.iter_mut().zip(&stored) {
            assert!(series.again(UtcMs(since), stored_by(one, now, since)));
        }
        let refs: Vec<&Series> = kept.iter().collect();
        // Nothing heard before then is stored any more.
        let walked = settled(now);
        assert!(history.update(&refs, &zone, UtcMs(walked)), "at {now}");
        step += 1;
        if step % 10 == 0 {
            let fresh: Vec<Series> = stored
                .iter()
                .map(|one| series(&stored_by(one, now, i64::MIN)))
                .collect();
            for (one, whole) in kept.iter().zip(&fresh) {
                assert!(one.first_nth() > 0);
                assert_eq!(one.windows(), &whole.windows()[one.first_nth()..]);
                assert_eq!(one.length_ms(), whole.length_ms());
                assert_eq!(one.last_heard(), whole.last_heard());
                assert_eq!(one.mark(walked), whole.mark(walked));
            }
            let all: Vec<&Series> = fresh.iter().collect();
            let made = History::new(&all, length, &zone, UtcMs(walked));
            assert!(history == made, "at {now}");
            // A copy taken on to now, as an ask takes it, is one made of everything at now.
            let mut ahead = history.clone();
            assert!(ahead.update(&refs, &zone, UtcMs(now)));
            let at_now = History::new(&all, length, &zone, UtcMs(now));
            assert!(ahead == at_now, "at {now}");
            for asked in 0..all.len() {
                let kept = ahead.forecast(&refs, asked, &zone, UtcMs(now));
                let fresh = at_now.forecast(&all, asked, &zone, UtcMs(now));
                assert_eq!(bits(&kept), bits(&fresh), "at {now}");
                said += usize::from(kept.is_some_and(|it| !it.answer.day_one));
                // Where no window ends before now, the history kept says the same unwalked.
                if history.holds(&refs, UtcMs(now)) {
                    let unwalked = history.forecast(&refs, asked, &zone, UtcMs(now));
                    assert_eq!(bits(&unwalked), bits(&fresh), "at {now}");
                }
            }
            assert_eq!(history.bytes(), made.bytes());
            checked += 1;
        }
        drop(refs);
        for series in &mut kept {
            series.forget(UtcMs(walked));
        }
    }
    assert!(checked >= 25, "{checked}");
    assert!(said >= 40, "{said} said");
}

#[test]
fn what_a_series_kept_and_forgetting_holds_stops_growing() {
    let length = 5 * HOUR;
    let all = history("acme", 9, T0, length, 800, 10 * MINUTE);
    let first = all.iter().filter(|it| it.at.0 < T0 + DAY);
    let mut kept = Series::of_keeping(first, UtcMs(T0 + DAY - HOUR)).unwrap();
    let (mut now, mut held) = (T0 + DAY, vec![]);
    while now < T0 + 800 * length {
        let since = now - HOUR;
        now += HOUR;
        let new = all.iter().filter(|it| it.at.0 >= since && it.at.0 <= now);
        assert!(kept.again(UtcMs(since), new));
        kept.forget(UtcMs(now - HOUR));
        held.push(kept.bytes());
    }
    let most = |some: &[usize]| some.iter().copied().max().unwrap();
    let (early, late) = (most(&held[500..1000]), most(&held[held.len() - 500..]));
    // As much after 800 windows as after 100, give or take a level or two: a few windows'.
    assert!(late < early + early / 4 && late < 8_000, "{early} {late}");
    let whole = series(&all);
    assert!(late * 50 < whole.bytes(), "{late} of {}", whole.bytes());
    assert_eq!(kept.windows(), &whole.windows()[kept.first_nth()..]);
}

#[test]
fn a_series_reads_again_only_what_it_kept() {
    let length = 5 * HOUR;
    let all = history("acme", 3, T0, length, 20, 10 * MINUTE);
    let half = T0 + 10 * length + HOUR;
    let before: Vec<_> = all.iter().filter(|it| it.at.0 < half).cloned().collect();
    // Made of all, it takes in only what comes after its newest.
    let mut of = series(&before);
    let newest = of.last_heard().unwrap();
    assert_eq!(of.kept_from(), UtcMs(newest + 1));
    let was = of.clone();
    assert!(!of.again(UtcMs(newest), &all));
    assert_eq!(of, was);
    assert!(of.again(UtcMs(newest + 1), &all));
    assert_eq!(of.windows(), series(&all).windows());
    // Kept from a moment, it reads again from then on, and once it forgot, from then on only.
    let mut kept = Series::of_keeping(&before, UtcMs(half - 2 * HOUR)).unwrap();
    assert!(!kept.again(UtcMs(half - 3 * HOUR), &all));
    assert!(kept.again(UtcMs(half - 2 * HOUR), &all));
    assert_eq!(kept.windows(), series(&all).windows());
    kept.forget(UtcMs(T0 + 15 * length));
    assert_eq!(kept.kept_from(), UtcMs(T0 + 15 * length));
    assert!(!kept.again(UtcMs(half), &all));
    let whole = series(&all);
    assert_eq!(kept.windows(), &whole.windows()[kept.first_nth()..]);
    assert_eq!(kept.first_nth(), 14);
    // Where nothing is left that it can place, nothing changes.
    let mut alone = Series::of_keeping(&all[..3], UtcMs(T0)).unwrap();
    let was = alone.clone();
    assert!(!alone.again(UtcMs(T0), &[] as &[LimitReading]));
    assert_eq!(alone, was);
}

#[test]
fn a_history_of_what_was_forgotten_answers_nothing() {
    let length = 5 * HOUR;
    let (asked, other) = two_accounts();
    let zone = Zone::utc();
    let (mut a, b) = (series(&asked), series(&other));
    let now = UtcMs(T0 + 50 * length + length / 3);
    let mut kept = History::new(&[&a, &b], length, &zone, now);
    assert_eq!(kept.at(), now);
    let said = kept.forecast(&[&a, &b], 0, &zone, now);
    assert!(said.is_some());
    // Up to where it was taken on, it answers as before.
    a.forget(now);
    assert_eq!(bits(&kept.forecast(&[&a, &b], 0, &zone, now)), bits(&said));
    let later = UtcMs(now.0 + 10 * MINUTE);
    assert!(kept.update(&[&a, &b], &zone, later));
    // Made of it, nothing; nor a replay.
    assert_eq!(
        History::new(&[&a, &b], length, &zone, later).forecast(&[&a, &b], 0, &zone, later),
        None
    );
    assert_eq!(forecast(&a, std::slice::from_ref(&b), &zone, later), None);
    assert!(replay(&[a.clone(), b.clone()], &zone).0.is_empty());
    // Forgotten past where it was taken on to, it holds no longer.
    a.forget(UtcMs(later.0 + 3 * length));
    assert!(!kept.holds(&[&a, &b], later));
    assert!(!kept.update(&[&a, &b], &zone, UtcMs(later.0 + 3 * length)));
}

/// Why whoever keeps a history takes it on no further than readings can come late: walked
/// past a moment of the grid before readings heard before that moment are stored, it keeps that
/// moment as it was known without them, and `again` and `update` both hold. It is then another
/// than one made of everything, and says other things.
#[test]
fn a_history_walked_past_a_reading_stored_later_is_another() {
    let length = 5 * HOUR;
    let zone = Zone::utc();
    let (asked, other) = two_accounts();
    // A moment of the grid of window 40 of `acme`: five and a half twelfths in.
    let start = T0 + 40 * length;
    let moment = start + length * 11 / 24;
    let walked = moment + MINUTE;
    let settled = walked - HOUR;
    // Heard in the 20 minutes before the moment, stored only after the walk.
    let late = |it: &LimitReading| (moment - 20 * MINUTE..=moment).contains(&it.at.0);
    let by = |all: &[LimitReading], now: i64, skip: bool| -> Vec<LimitReading> {
        let them = all
            .iter()
            .filter(|it| it.at.0 <= now && !(skip && late(it)));
        them.cloned().collect()
    };
    let mut kept = [
        Series::of_keeping(by(&asked, walked, true), UtcMs(settled)).unwrap(),
        Series::of_keeping(by(&other, walked, false), UtcMs(settled)).unwrap(),
    ];
    let mut history = History::new(&[&kept[0], &kept[1]], length, &zone, UtcMs(walked));
    let whole = series(&by(&asked, walked, false));
    let open = |one: &Series| one.open_at(moment).unwrap().level(moment).unwrap();
    assert_ne!(
        open(&kept[0]),
        open(&whole),
        "the readings left out change nothing"
    );
    // They come, and are read again from where it settled: everything holds.
    let mut now = walked + 2 * MINUTE;
    for (one, all) in kept.iter_mut().zip([&asked, &other]) {
        let since = by(all, now, false)
            .into_iter()
            .filter(|it| it.at.0 >= settled);
        assert!(one.again(UtcMs(settled), since.collect::<Vec<_>>()));
    }
    assert!(history.update(&[&kept[0], &kept[1]], &zone, UtcMs(now)));
    let fresh = |now: i64| {
        [
            series(&by(&asked, now, false)),
            series(&by(&other, now, false)),
        ]
    };
    let all = fresh(now);
    let made = History::new(&[&all[0], &all[1]], length, &zone, UtcMs(now));
    assert!(
        history != made,
        "the history taken on is the one made of everything"
    );
    // And after the window ends, what each says.
    now = start + length + 20 * MINUTE;
    let all = fresh(now);
    let refs = [&all[0], &all[1]];
    assert!(history.update(&refs, &zone, UtcMs(now)));
    let made = History::new(&refs, length, &zone, UtcMs(now));
    let differ = (0..2).filter(|&at| {
        let said = history.forecast(&refs, at, &zone, UtcMs(now));
        bits(&said) != bits(&made.forecast(&refs, at, &zone, UtcMs(now)))
    });
    assert!(differ.count() > 0, "they say the same");
}

/// The point said lies within the range said with it, and is never under what is used now:
/// what is shown rounded keeps both (`at_reset` in the daemon's answer).
#[test]
fn the_point_said_is_within_its_range_and_over_what_is_used() {
    let length = 5 * HOUR;
    let zone = Zone::utc();
    let (mut outside, mut ranged, mut under) = (0, 0, 0);
    let eventful_pair = (
        eventful("acme", 3, T0, length, 80),
        eventful("globex", 4, T0 + 2 * HOUR, length, 80),
    );
    for (a, b) in [two_accounts(), eventful_pair] {
        let all = [series(&a), series(&b)];
        let refs = [&all[0], &all[1]];
        let mut now = T0 + 30 * length;
        let mut history = History::new(&refs, length, &zone, UtcMs(now));
        while now < T0 + 69 * length {
            now += 7 * MINUTE;
            assert!(history.update(&refs, &zone, UtcMs(now)));
            for (asked, one) in all.iter().enumerate() {
                let Some(said) = history.forecast(&refs, asked, &zone, UtcMs(now)) else {
                    continue;
                };
                let level = one.open_at(now).unwrap().level(now).unwrap();
                under += usize::from(said.at_reset < level);
                if let Some((low, high)) = said.range {
                    ranged += 1;
                    assert!(low <= high);
                    let (low, high) = (low - 1e-9, high + 1e-9);
                    outside += usize::from(said.at_reset < low || said.at_reset > high);
                }
            }
        }
    }
    assert!(ranged > 1000, "{ranged}");
    assert_eq!((outside, under), (0, 0), "of {ranged}");
}

/// The moment of the grid a moment of a replay was asked at.
fn grid_of(moment: &crate::Moment) -> usize {
    (moment.share * crate::GRID as f64 - 0.5).round() as usize
}

fn handed_in(percent: f64) -> Value {
    Value {
        percent,
        version: 3,
        weights: Some([7; 32]),
    }
}

fn accounts() -> Vec<Option<AccountId>> {
    ["acme", "globex"]
        .map(|name| Some(AccountId::in_realm("anthropic", name)))
        .to_vec()
}

#[test]
fn a_rule_that_has_no_answer_at_a_moment_is_not_scored_there_and_the_others_are_as_before() {
    let (asked, other) = two_accounts();
    let zone = Zone::fixed(60);
    let all = [series(&asked), series(&other)];
    let (plain, _) = replay(&all, &zone);
    // "Past, self-scaled", worked out elsewhere: what it says here, handed in at every moment,
    // is what it says here. Not those the chooser picks from, which must always have an
    // answer, nor the chooser.
    let mut every = Foreign::of(&[Rule::PastScaled, Rule::Last, Rule::Pace, Rule::Chosen]);
    assert_eq!(every.rules(), [Rule::PastScaled]);
    let mut some = every.clone();
    let whose = accounts();
    for moment in &plain {
        let (account, grid) = (whose[moment.series].as_ref().unwrap(), grid_of(moment));
        // As the moment of reset is said again with every answer: never the same to the
        // millisecond.
        let resets = UtcMs(moment.resets.0 + (grid as i64 - 6) * 7);
        let value = handed_in(moment.answer.of(Rule::PastScaled));
        every.add_graded(Rule::PastScaled, account, resets, grid, value);
        if grid.is_multiple_of(2) {
            some.add_graded(Rule::PastScaled, account, resets, grid, value);
        }
    }
    let with = |foreign: Foreign| {
        let besides = Besides {
            accounts: whose.clone(),
            foreign: std::sync::Arc::new(foreign),
            ..Besides::default()
        };
        replay_with(&all, &zone, &besides).0
    };
    assert_eq!(format!("{plain:?}"), format!("{:?}", with(every.clone())));
    // Of an account, wherever its series is: the same, of the series the other way round.
    let swapped = [all[1].clone(), all[0].clone()];
    let besides = Besides {
        accounts: whose.iter().rev().cloned().collect(),
        foreign: std::sync::Arc::new(every),
        ..Besides::default()
    };
    let (other_way, _) = replay_with(&swapped, &zone, &besides);
    let (plain_other_way, _) = replay(&swapped, &zone);
    assert_eq!(format!("{plain_other_way:?}"), format!("{other_way:?}"));
    // Handed in at half the moments: at the others it has nothing to say, and nothing of it
    // is scored there.
    let masked = with(some);
    assert_eq!(masked.len(), plain.len());
    let (mut lacked, mut fewer) = (0, 0);
    for (one, other) in plain.iter().zip(&masked) {
        let (before, now) = (&one.answer, &other.answer);
        assert_eq!((one.series, one.at), (other.series, other.at));
        for rule in Rule::ALL.into_iter().filter(|it| *it != Rule::PastScaled) {
            assert_eq!(
                before.of(rule).to_bits(),
                now.of(rule).to_bits(),
                "{rule:?}"
            );
            assert_eq!(before.had(rule), now.had(rule));
        }
        assert_eq!(before.chosen, now.chosen);
        let score = &now.score;
        assert_eq!(
            score.missed(Rule::Pace).to_bits(),
            before.score.missed(Rule::Pace).to_bits()
        );
        assert_eq!(score.moments.to_bits(), before.score.moments.to_bits());
        if grid_of(other).is_multiple_of(2) {
            assert!(now.had(Rule::PastScaled));
            assert_eq!(
                now.of(Rule::PastScaled).to_bits(),
                before.of(Rule::PastScaled).to_bits()
            );
        } else {
            lacked += 1;
            assert!(!now.had(Rule::PastScaled));
            assert_eq!(now.range(Rule::PastScaled), None);
        }
        let answered = |rule: Rule| score.answered[rule.index()];
        assert_eq!(answered(Rule::Pace).to_bits(), score.moments.to_bits());
        if answered(Rule::PastScaled) < answered(Rule::Pace) {
            fewer += 1;
            let pace_then = score.pace_where[Rule::PastScaled.index()];
            assert!(pace_then < score.missed(Rule::Pace), "{pace_then}");
        }
    }
    assert!(lacked > 500, "{lacked}");
    assert!(fewer > 500, "{fewer}");
}

#[test]
fn the_chooser_never_picks_a_rule_that_has_no_answer() {
    let (asked, other) = two_accounts();
    let zone = Zone::fixed(60);
    let all = [series(&asked), series(&other)];
    let refs: Vec<&Series> = all.iter().collect();
    let length = 5 * HOUR;
    let mut walk = crate::table::Walk::new(2, length);
    let made = T0 + 60 * length;
    walk.to(&refs, &zone, made, &crate::By::default());
    let mut picked = 0;
    for share in [0.2, 0.45, 0.7, 0.95] {
        let at = made + (share * length as f64) as i64;
        let Some(window) = all[0].open_at(at) else {
            continue;
        };
        let now = crate::rules::Now::of(window, at, length, &zone).unwrap();
        let every = [true; Rule::ALL.len()];
        let first = crate::rules::pick(&walk.table, &now, &every);
        // Whatever it picks with every rule answering, it picks none that has nothing to say,
        // and the same as before where that one was not the pick.
        for rule in CHOSEN_FROM {
            let mut had = every;
            had[rule.index()] = false;
            let without = crate::rules::pick(&walk.table, &now, &had);
            assert_ne!(without, rule, "{share}");
            if rule != first {
                assert_eq!(without, first, "{share} {rule:?}");
            }
        }
        picked += 1;
    }
    assert!(picked >= 3, "{picked}");
}

#[test]
fn what_is_handed_in_of_an_open_window_is_said_while_it_is_fresh() {
    let length = 5 * HOUR;
    let (asked, other) = two_accounts();
    let zone = Zone::utc();
    let all = [series(&asked), series(&other)];
    let refs: Vec<&Series> = all.iter().collect();
    let made = T0 + 50 * length + length / 3;
    let resets = all[0].open_at(made).unwrap().resets;
    let whose = accounts();
    let (acme, globex) = (whose[0].as_ref().unwrap(), whose[1].as_ref().unwrap());
    let rule = Rule::PastScaled;
    let mut foreign = Foreign::of(&[rule]);
    // Each says the moment of reset a little differently, as a server says it.
    let said = |minutes: i64| UtcMs(made + minutes * MINUTE);
    foreign.add_live(rule, acme, UtcMs(resets - 3), said(-3), handed_in(99.0));
    foreign.add_live(rule, acme, UtcMs(resets + 2), said(-1), handed_in(97.0));
    // Of another window, another account, and a rule it is not of.
    foreign.add_live(rule, acme, UtcMs(resets + length), said(0), handed_in(1.0));
    foreign.add_live(rule, globex, UtcMs(resets), said(0), handed_in(2.0));
    foreign.add_live(Rule::Past, acme, UtcMs(resets), said(0), handed_in(1.0));
    let besides = Besides {
        accounts: whose.clone(),
        foreign: std::sync::Arc::new(foreign),
        ..Besides::default()
    };
    let mut history = History::new_with(&refs, length, &zone, UtcMs(made), &besides);
    let at = |history: &History, minutes: i64| {
        let said = history.forecast(&refs, 0, &zone, UtcMs(made + minutes * MINUTE));
        said.unwrap().answer
    };
    assert_eq!(at(&history, 0).of(rule), 97.0);
    assert!(at(&history, 0).had(rule));
    assert_eq!(at(&history, 4).of(rule), 97.0);
    // Six minutes on, the newest is too old to be what it says now.
    assert!(!at(&history, 6).had(rule));
    assert!(at(&history, 6).had(Rule::Past));
    let plain = History::new(&refs, length, &zone, UtcMs(made));
    let past = plain.forecast(&refs, 0, &zone, UtcMs(made)).unwrap().answer;
    assert_eq!(
        at(&history, 0).of(Rule::Past).to_bits(),
        past.of(Rule::Past).to_bits()
    );
    // Told again what was spent, it keeps what was handed in.
    let spend = Spend::new([(acme.clone(), spent(0, 20, 9..17, "claude-opus-4"))]);
    history.spent(&spend, &zone);
    assert_eq!(at(&history, 0).of(rule), 97.0);
    assert_eq!(history.foreign(), &besides.foreign);
}

#[test]
fn what_was_handed_in_before_a_limit_was_given_back_is_not_said_after_it() {
    let length = 5 * HOUR;
    let resets = T0 + length;
    // Up to 60 in two hours, then given back at 150 minutes: further under than an answer that
    // came late can be, so believed at once.
    let mut readings: Vec<LimitReading> = (0..24)
        .map(|n| {
            reading(
                "acme",
                T0 + n * 5 * MINUTE,
                n as f64 * 2.5,
                Some(resets),
                length,
            )
        })
        .collect();
    for minutes in [150, 155, 161, 166, 171] {
        readings.push(reading(
            "acme",
            T0 + minutes * MINUTE,
            2.0,
            Some(resets),
            length,
        ));
    }
    let one = series(&readings);
    let fell = one.open_at(T0 + 171 * MINUTE).unwrap().fell.unwrap();
    let said = |minutes: i64| UtcMs(T0 + minutes * MINUTE);
    assert!(said(148).0 < fell && fell <= said(150).0);
    let acme = AccountId::in_realm("anthropic", "acme");
    let mut foreign = Foreign::of(&[Rule::PastScaled]);
    foreign.add_live(
        Rule::PastScaled,
        &acme,
        UtcMs(resets),
        said(148),
        handed_in(80.0),
    );
    let besides = Besides {
        accounts: vec![Some(acme)],
        foreign: std::sync::Arc::new(foreign),
        ..Besides::default()
    };
    let refs = [&one];
    let zone = Zone::utc();
    let ask = |minutes: i64| {
        let history = History::new_with(&refs, length, &zone, said(minutes), &besides);
        let answer = history.forecast(&refs, 0, &zone, said(minutes));
        answer.unwrap().answer
    };
    // Before the fall was known it is fresh; after it, it was said of the level given back.
    assert!(ask(149).had(Rule::PastScaled));
    assert!(!ask(151).had(Rule::PastScaled));
}

#[test]
fn what_is_asked_besides_counts_for_nothing_and_is_what_was_said_then() {
    let (asked, other) = two_accounts();
    let zone = Zone::fixed(60);
    let all = [series(&asked), series(&other)];
    let (plain, _) = replay(&all, &zone);
    let shares = [0.1, 0.325, 0.55, 0.925];
    let (moments, probed, _) = crate::walked(&all, &zone, &Besides::default(), &shares);
    assert_eq!(format!("{plain:?}"), format!("{moments:?}"));
    assert!(probed.len() > 400, "{}", probed.len());
    assert_eq!(probed, replay_at(&all, &zone, &shares, &Besides::default()));
    let refs: Vec<&Series> = all.iter().collect();
    for moment in probed.iter().step_by(37) {
        assert!(
            shares
                .iter()
                .any(|share| (share - moment.share).abs() < 1e-6)
        );
        let history = History::new(&refs, 5 * HOUR, &zone, moment.at);
        let then = history
            .forecast(&refs, moment.series, &zone, moment.at)
            .unwrap();
        assert_eq!(format!("{:?}", then.answer), format!("{:?}", moment.answer));
    }
}

/// Of `account`, what was spent: a dollar of `model` in each quarter hour of `hours` of each day.
fn spent(from_day: i64, days: i64, hours: std::ops::Range<i64>, model: &str) -> Vec<Spent> {
    let mut spent = vec![];
    for day in from_day..from_day + days {
        for hour in hours.clone() {
            for quarter in 0..4 {
                let at = T0 + day * DAY + hour * HOUR + quarter * 15 * MINUTE;
                spent.push(Spent {
                    slot: UtcMs(at).slot(),
                    family: Family::of(model),
                    dollars: Some(1.0),
                });
            }
        }
    }
    spent
}

#[test]
fn a_history_given_what_was_spent_taken_on_says_what_one_made_then_says() {
    let (asked, other) = two_accounts();
    // Of the first account, from the first day: busy from 9 to 17, and one hour unpriced.
    let mut first = spent(0, 20, 9..17, "claude-fable-4");
    first[3].dollars = None;
    let besides = Besides {
        accounts: accounts(),
        spend: Spend::new([(AccountId::in_realm("anthropic", "acme"), first)]),
        ..Besides::default()
    };
    taken_on_and_made_with(&asked, &other, &besides);
}

#[test]
fn what_was_spent_says_when_anything_was_used() {
    assert_eq!(Family::of("claude-opus-4-1"), Family::Opus);
    assert_eq!(Family::of("Claude-Sonnet-4.5"), Family::Sonnet);
    assert_eq!(Family::of("gpt-5"), Family::Other);
    let zone = Zone::fixed(60);
    let mut spent = spent(0, 14, 9..12, "claude-haiku-4");
    // Nothing priced at 20:00 on the third day, and nothing at all at 21:00 on the fourth.
    spent.push(Spent {
        slot: UtcMs(T0 + 2 * DAY + 20 * HOUR).slot(),
        family: Family::Other,
        dollars: None,
    });
    spent.push(Spent {
        slot: UtcMs(T0 + 3 * DAY + 21 * HOUR).slot(),
        family: Family::Other,
        dollars: Some(0.0),
    });
    let activity = crate::spend::Activity::of(&spent, &zone).unwrap();
    let today = zone.day_of(UtcMs(T0 + 14 * DAY));
    // Nothing of the first day before it is over.
    assert_eq!(activity.grid(zone.day_of(UtcMs(T0))), None);
    let grid = activity.grid(today).unwrap();
    // On the clock an hour ahead of UTC: 10 to 13. T0 was a Friday; two of each weekday.
    let friday = crate::spend::weekday(zone.day_of(UtcMs(T0)));
    assert_eq!(friday, 5);
    assert_eq!(grid[friday][10], 1.0);
    assert_eq!(grid[friday][12], 1.0);
    assert_eq!(grid[friday][13], 0.0);
    assert_eq!(grid[friday][9], 0.0);
    // Something unpriced was used, once in two Sundays; nothing that cost nothing was.
    let sunday = (friday + 2) % 7;
    assert_eq!(grid[sunday][21], 0.5);
    assert_eq!(grid[(friday + 3) % 7][22], 0.0);
}

/// What 0.9 made of what was spent (`EngineFeatures.buildActivityGrid`), day by day from the
/// first: for [`crate::spend::Activity::grid`] to be checked against.
fn activity_as_0_9(
    spent: &[Spent],
    zone: &Zone,
    today: pacer_domain::Day,
) -> Option<[[f64; 24]; 7]> {
    let day_of = |one: &Spent| zone.day_of(one.slot.start());
    let first = spent.iter().map(day_of).min()?;
    if today.0 <= first.0 {
        return None;
    }
    let mut count = [0.0; 7];
    let mut active = [[0.0; 24]; 7];
    for day in first.0..today.0 {
        let weekday = crate::spend::weekday(pacer_domain::Day(day));
        count[weekday] += 1.0;
        for hour in 0..24 {
            let used = spent.iter().any(|one| {
                let at = one.slot.start();
                zone.day_of(at).0 == day
                    && zone.minute_of_day(at) / 60 == hour
                    && one.dollars.is_none_or(|dollars| dollars > 0.0)
            });
            if used {
                active[weekday][hour as usize] += 1.0;
            }
        }
    }
    for (row, count) in active.iter_mut().zip(count) {
        if count > 0.0 {
            for cell in row.iter_mut() {
                *cell /= count;
            }
        }
    }
    Some(active)
}

#[test]
fn what_was_spent_is_read_in_one_go_of_the_week_on_any_day() {
    let zone = Zone::fixed(-300);
    let mut all = spent(3, 30, 9..12, "claude-opus-4");
    all.extend(spent(10, 4, 20..23, "claude-sonnet-4"));
    all.extend(spent(40, 2, 1..2, "claude-haiku-4"));
    all[5].dollars = None;
    all[9].dollars = Some(0.0);
    let activity = crate::spend::Activity::of(&all, &zone).unwrap();
    let first = zone.day_of(UtcMs(T0)).0;
    // Before the first day, every day of it, and long after the last: the same, to the bit.
    for day in first - 2..first + 70 {
        let day = pacer_domain::Day(day);
        assert_eq!(
            format!("{:?}", activity.grid(day)),
            format!("{:?}", activity_as_0_9(&all, &zone, day)),
            "{day}"
        );
    }
}

#[test]
fn a_history_counts_what_it_keeps_of_what_was_spent() {
    let (asked, other) = two_accounts();
    let all = [series(&asked), series(&other)];
    let refs: Vec<&Series> = all.iter().collect();
    let zone = Zone::fixed(60);
    let now = UtcMs(T0 + 40 * 5 * HOUR);
    let plain = History::new(&refs, 5 * HOUR, &zone, now);
    let acme = AccountId::in_realm("anthropic", "acme");
    let besides = Besides {
        accounts: accounts(),
        spend: Spend::new([(acme, spent(0, 400, 0..24, "claude-opus-4"))]),
        ..Besides::default()
    };
    let with = History::new_with(&refs, 5 * HOUR, &zone, now, &besides);
    // 400 days of spending around the clock, as running counts: not the 38,400 quarter hours.
    let kept = with.bytes() - plain.bytes();
    assert!(kept >= 400 * 48, "{kept}");
    assert!(kept < 400 * 48 + 2_000, "{kept}");
}
