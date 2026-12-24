use super::*;

const MIN: i64 = MINUTE_MS;
const WEEK: i64 = 7 * 24 * HOUR_MS;
/// Far from any reset.
const RESETS: i64 = 400 * HOUR_MS;
/// Points of the limit a dollar.
const RATE: f64 = 0.25;

/// What is spent in a minute of an hour: more in some hours than in others, as people work.
fn per_minute(hour: i64) -> f64 {
    [0.05, 0.1, 0.15][hour.rem_euclid(3) as usize]
}

/// A limit that rises a quarter point a dollar, spent each minute, read every 5 minutes in
/// whole points, from `from` for `hours`: what it truly was is given back.
fn steady(meters: &mut Meters<u8>, key: u8, from: i64, hours: i64, level: f64) -> f64 {
    let mut level = level;
    for minute in 0..hours * 60 {
        let at = from + minute * MIN;
        let spent = per_minute(at / HOUR_MS);
        meters.spend(&key, UtcMs(at), "claude-opus", &opus(spent));
        level += RATE * spent;
        if minute % 5 == 4 {
            meters.read(&key, &reading(at + 1, level.floor(), RESETS));
        }
    }
    level
}

/// The last reading of [`steady`].
fn last_of(from: i64, hours: i64) -> i64 {
    from + (hours * 60 - 1) * MIN + 1
}

fn opus(dollars: f64) -> Parts {
    [
        dollars * 0.2,
        dollars * 0.5,
        dollars * 0.2,
        dollars * 0.1,
        0.0,
    ]
}

fn reading(at: i64, percent: f64, resets: i64) -> Reading<'static> {
    Reading {
        at: UtcMs(at),
        percent,
        resets: Some(UtcMs(resets)),
        source: "usage",
        step: 1.0,
    }
}

fn one(plan: Option<&str>) -> Meters<u8> {
    let mut meters = Meters::default();
    meters.add(0, "week", plan, WEEK);
    meters
}

#[test]
fn a_family_is_the_words_of_a_name() {
    assert_eq!(family("claude-opus-4-5-20251101"), "claude-opus");
    assert_eq!(family("claude-sonnet-4-5"), "claude-sonnet");
    assert_eq!(family("Model A"), "model-a");
    assert_eq!(family(""), "");
}

#[test]
fn what_was_spent_since_the_reading_is_added_at_its_rate() {
    let mut meters = one(None);
    let level = steady(&mut meters, 0, 0, 30, 0.0);
    let last = last_of(0, 30);
    // Ten minutes more, a dime each, and no reading.
    for minute in 0..10 {
        meters.spend(&0, UtcMs(last + minute * MIN), "claude-opus", &opus(0.1));
    }
    let live = meters.estimate(&0, UtcMs(last + 10 * MIN)).unwrap();
    assert!(live.is_estimate);
    assert_eq!(live.basis, Basis::Own);
    assert_eq!((live.read_at, live.reading), (UtcMs(last), level.floor()));
    // A dollar at a quarter of a point, and the carry.
    let added = live.exact - live.reading;
    assert!((0.2..1.3).contains(&added), "{live:?}");
    assert_eq!(live.whole, live.exact.floor());
    assert!(live.shown >= live.whole && live.shown < live.whole + 1.0);
    assert_eq!((live.shown * 10.0).round() / 10.0, live.shown);
    assert_eq!(live.added, live.whole - live.reading);
    assert_eq!(live.until, UtcMs(last + STANDS_MS));
}

#[test]
fn with_nothing_spent_since_it_is_the_reading() {
    let mut meters = one(None);
    let level = steady(&mut meters, 0, 0, 30, 0.0);
    // Read again two hours on: no estimate stood for it to agree with.
    let at = last_of(0, 30) + 2 * HOUR_MS;
    meters.read(&0, &reading(at, level.floor(), RESETS));
    let live = meters.estimate(&0, UtcMs(at + 2 * MIN)).unwrap();
    assert!(!live.is_estimate && !live.is_added);
    assert_eq!(
        (live.shown, live.whole, live.added),
        (live.reading, live.reading, 0.0)
    );
}

/// Ten minutes of spend after the last reading of [`steady`], and the estimate then.
fn estimated(meters: &mut Meters<u8>, last: i64) -> Live {
    for minute in 0..10 {
        meters.spend(&0, UtcMs(last + minute * MIN), "claude-opus", &opus(0.1));
    }
    let live = meters.estimate(&0, UtcMs(last + 10 * MIN)).unwrap();
    assert!(live.is_estimate && live.is_added, "{live:?}");
    live
}

/// A reading that the estimate floors to does not take it off the screens: it goes on from
/// the reading, still an estimate, and what is shown is not under what the estimate was as the
/// reading came. Its whole points, which the gate and the alerts judge, are what they were
/// without this.
///
/// That holds until the next reading and no longer: across the next one, what is shown is what
/// the estimate was as that one came, never what the one before held. Held from what was shown,
/// a hold went on from reading to reading, and the number stayed at the highest the estimate had
/// reached while the readings said that point (42.9 for hours, where it said 42.3).
#[test]
fn a_reading_that_agrees_with_the_estimate_does_not_replace_it() {
    let mut meters = one(None);
    steady(&mut meters, 0, 0, 30, 0.0);
    let last = last_of(0, 30);
    let before = estimated(&mut meters, last);
    let at = last + 10 * MIN;
    assert!(before.agrees(before.whole, 1.0));
    meters.read(&0, &reading(at, before.whole, RESETS));
    let after = meters.estimate(&0, UtcMs(at)).unwrap();
    assert!(after.is_estimate, "{after:?}");
    assert!(!after.is_added, "nothing was spent since: {after:?}");
    assert_eq!((after.reading, after.read_at), (before.whole, UtcMs(at)));
    assert_eq!((after.whole, after.added), (before.whole, 0.0));
    assert!(after.shown >= before.shown, "{after:?} after {before:?}");
    assert_eq!(after.said, before.exact.max(after.exact));
    assert!(after.exact >= after.reading && after.exact < after.reading + 1.0);
    assert_eq!(after.until, UtcMs(at + STANDS_MS));
    // And across the next one that agrees, with a little spent between: what the estimate was
    // as it came, which is under what the reading before held.
    meters.spend(&0, UtcMs(at + MIN), "claude-opus", &opus(0.01));
    let between = meters.estimate(&0, UtcMs(at + 2 * MIN)).unwrap();
    assert!(between.is_estimate && between.is_added);
    assert!(between.shown >= after.shown);
    assert!(between.said > between.exact, "still held: {between:?}");
    meters.read(&0, &reading(at + 2 * MIN, before.whole, RESETS));
    let again = meters.estimate(&0, UtcMs(at + 2 * MIN)).unwrap();
    assert!(again.is_estimate, "{again:?}");
    let as_it_came = in_point(between.exact, before.whole, 1.0);
    assert_eq!(again.said, as_it_came.max(again.exact), "{again:?}");
    assert!(again.said < between.said, "{again:?} after {between:?}");
}

/// A reading of another window, as when the limit started again before its reset, does not
/// carry the old window's estimate on, even where it says the same point: it is the reading.
#[test]
fn a_reading_of_another_window_is_the_reading_even_where_it_agrees() {
    let mut meters = one(None);
    steady(&mut meters, 0, 0, 30, 0.0);
    let last = last_of(0, 30);
    let before = estimated(&mut meters, last);
    let at = last + 10 * MIN;
    assert!(before.agrees(before.whole, 1.0) && !before.restarted);
    // Started again early: its reset is a week from now, not RESETS.
    meters.read(&0, &reading(at, before.whole, at + WEEK));
    let after = meters.estimate(&0, UtcMs(at)).unwrap();
    assert!(!after.is_estimate, "{after:?}");
    assert_eq!((after.shown, after.whole), (before.whole, before.whole));
}

/// After the window was reset, the estimate of the new one goes on across the first reading of
/// it, which no reading before was of.
#[test]
fn an_estimate_of_a_window_that_started_again_goes_on_across_its_first_reading() {
    let mut meters = Meters::default();
    let length = 5 * HOUR_MS;
    meters.add(0u8, "short", None, length);
    let resets = 30 * HOUR_MS;
    let (mut level, mut end): (f64, i64) = (0.0, length);
    for minute in 0..30 * 60 {
        let at = minute * MIN;
        if at >= end {
            end += length;
            level = 0.0;
        }
        let spent = per_minute(at / HOUR_MS) * 4.0;
        meters.spend(&0, UtcMs(at), "claude-opus", &opus(spent));
        level += RATE * spent;
        if minute % 5 == 4 {
            meters.read(&0, &reading(at + 1, level.floor(), end));
        }
    }
    meters.spend(&0, UtcMs(resets + MIN), "claude-opus", &opus(4.0));
    let before = meters.estimate(&0, UtcMs(resets + 2 * MIN)).unwrap();
    assert!(before.restarted && before.is_estimate, "{before:?}");
    let at = resets + 3 * MIN;
    meters.read(&0, &reading(at, before.whole, resets + length));
    let after = meters.estimate(&0, UtcMs(at)).unwrap();
    assert!(after.is_estimate && !after.restarted, "{after:?}");
    assert_eq!((after.reading, after.whole), (before.whole, before.whole));
    assert_eq!(after.said, before.exact.max(after.exact));
}

/// One that the estimate rounds up to: it goes on from that reading, never under it.
#[test]
fn a_reading_that_the_estimate_rounds_to_does_not_replace_it() {
    let mut meters = one(None);
    steady(&mut meters, 0, 0, 30, 0.0);
    let last = last_of(0, 30);
    let mut at = last;
    // Spend until the estimate is past the half of its point.
    let before = loop {
        meters.spend(&0, UtcMs(at), "claude-opus", &opus(0.1));
        at += MIN;
        let live = meters.estimate(&0, UtcMs(at)).unwrap();
        if live.said - live.whole >= 0.6 {
            break live;
        }
        assert!(at < last + 50 * MIN, "{live:?}");
    };
    let next = before.whole + 1.0;
    assert!(before.agrees(next, 1.0) && !before.agrees(next + 1.0, 1.0));
    meters.read(&0, &reading(at, next, RESETS));
    let after = meters.estimate(&0, UtcMs(at)).unwrap();
    assert!(after.is_estimate, "{after:?}");
    assert_eq!((after.whole, after.added), (next, 0.0));
    assert!(after.shown >= next && after.shown < next + 1.0, "{after:?}");
}

/// One that says otherwise puts the estimate where it says, at once: the reading and its
/// carry, with nothing kept of what was shown. It is still an estimate: with the first cent
/// spent after the reading it was one again in any case, and until then every screen went back
/// to the whole reading, with every reading of a limit that had run a point ahead.
#[test]
fn a_reading_that_says_otherwise_moves_the_estimate_to_it() {
    for off in [-1.0, 2.0] {
        let mut meters = one(None);
        steady(&mut meters, 0, 0, 30, 0.0);
        let last = last_of(0, 30);
        let before = estimated(&mut meters, last);
        let at = last + 10 * MIN;
        let said = before.whole + off;
        assert!(!before.agrees(said, 1.0));
        meters.read(&0, &reading(at, said, RESETS));
        let after = meters.estimate(&0, UtcMs(at)).unwrap();
        assert!(after.is_estimate && !after.is_added, "{after:?}");
        assert_eq!((after.whole, after.added), (said, 0.0));
        assert_eq!((after.reading, after.said), (said, after.exact));
        assert!(after.shown >= said && after.shown < said + 1.0, "{after:?}");
        // What it is with a cent spent since, less the cent.
        meters.spend(&0, UtcMs(at + MIN), "claude-opus", &opus(0.01));
        let then = meters.estimate(&0, UtcMs(at + MIN)).unwrap();
        assert!(then.is_added && then.exact - after.exact < 0.05, "{then:?}");
    }
    // A full limit is the reading.
    let mut meters = one(None);
    steady(&mut meters, 0, 0, 30, 0.0);
    let last = last_of(0, 30);
    estimated(&mut meters, last);
    meters.read(&0, &reading(last + 10 * MIN, 100.0, RESETS));
    let full = meters.estimate(&0, UtcMs(last + 10 * MIN)).unwrap();
    assert!(!full.is_estimate, "{full:?}");
    assert_eq!(full.shown, 100.0);
}

/// With nothing spent here for an hour, the next reading is the reading again: an estimate
/// does not go on for days on a computer that does nothing.
#[test]
fn an_estimate_goes_on_across_readings_only_while_something_was_spent_lately() {
    let mut meters = one(None);
    steady(&mut meters, 0, 0, 30, 0.0);
    let last = last_of(0, 30);
    let before = estimated(&mut meters, last);
    // The last of it was spent at `last + 9 min`. Read every 10 minutes at the same level.
    let spent = last + 9 * MIN;
    for tenth in 1..=8 {
        let at = last + tenth * 10 * MIN;
        meters.read(&0, &reading(at, before.whole, RESETS));
        let live = meters.estimate(&0, UtcMs(at + MIN)).unwrap();
        assert_eq!(
            live.is_estimate,
            at - spent <= STANDS_MS,
            "{tenth}: {live:?}"
        );
        assert_eq!(live.whole, before.whole);
    }
    let live = meters.estimate(&0, UtcMs(last + 85 * MIN)).unwrap();
    assert!(!live.is_estimate);
    assert_eq!(live.shown, before.whole);
}

/// What whoever keeps the meters says where it has a newer reading than they took: the same
/// estimate from that reading, where it agrees.
#[test]
fn an_estimate_goes_on_from_a_reading_the_meters_have_not_taken() {
    let mut meters = one(None);
    steady(&mut meters, 0, 0, 30, 0.0);
    let before = estimated(&mut meters, last_of(0, 30));
    let onto = before.onto(before.whole, 1.0).unwrap();
    assert!(onto.is_estimate);
    assert_eq!((onto.reading, onto.whole), (before.whole, before.whole));
    assert_eq!((onto.shown, onto.added), (before.shown, 0.0));
    assert_eq!(onto.until, before.until);
    assert!(
        onto.range
            .is_none_or(|(low, high)| low >= onto.reading && low <= onto.whole && high >= low)
    );
    // Of one that a reading before held up, the estimate as it is: no hold goes on.
    let held = Live {
        said: before.whole + 0.95,
        ..before
    };
    assert!(held.said > before.exact, "{before:?}");
    let onto = held.onto(before.whole, 1.0).unwrap();
    assert_eq!(onto.said, before.exact);
    assert_eq!(before.onto(before.whole + 2.0, 1.0), None);
    assert_eq!(before.onto(before.whole - 1.0, 1.0), None);
    // A full limit is the reading.
    assert_eq!(before.onto(100.0, 1.0), None);
    // And the reading itself, with nothing spent since, is nothing to go on with.
    let reading = Live {
        is_estimate: false,
        ..before
    };
    assert_eq!(reading.onto(before.whole, 1.0), None);
}

#[test]
fn it_stands_down_an_hour_after_its_reading() {
    let mut meters = one(None);
    steady(&mut meters, 0, 0, 30, 0.0);
    let last = last_of(0, 30);
    assert!(meters.estimate(&0, UtcMs(last + STANDS_MS)).is_ok());
    assert_eq!(
        meters.estimate(&0, UtcMs(last + STANDS_MS + 1)),
        Err(Down::Stale)
    );
}

#[test]
fn it_is_never_under_the_reading_nor_over_100() {
    let mut meters = one(None);
    let level = steady(&mut meters, 0, 0, 30, 50.0);
    assert!(level < 100.0);
    let now = UtcMs(last_of(0, 30) + 30 * MIN);
    meters.spend(&0, UtcMs(now.0 - 1), "claude-opus", &opus(5000.0));
    let live = meters.estimate(&0, now).unwrap();
    assert_eq!((live.whole, live.shown), (100.0, 100.0));
    assert!(
        live.range
            .is_none_or(|(low, high)| low >= live.reading && high <= 100.0)
    );
    // A reading of a full limit is the reading.
    let end = 30 * HOUR_MS + 31 * MIN;
    meters.read(&0, &reading(end, 100.0, RESETS));
    meters.spend(&0, UtcMs(end + 1), "claude-opus", &opus(1.0));
    let live = meters.estimate(&0, UtcMs(end + MIN)).unwrap();
    assert!(!live.is_estimate);
    assert_eq!(live.shown, 100.0);
}

#[test]
fn after_a_reset_it_starts_from_nothing_and_after_a_window_more_it_says_nothing() {
    let mut meters = Meters::default();
    let length = 5 * HOUR_MS;
    meters.add(0u8, "short", None, length);
    let resets = 30 * HOUR_MS;
    let (mut level, mut end): (f64, i64) = (0.0, length);
    for minute in 0..30 * 60 {
        let at = minute * MIN;
        if at >= end {
            end += length;
            level = 0.0;
        }
        let spent = per_minute(at / HOUR_MS) * 4.0;
        meters.spend(&0, UtcMs(at), "claude-opus", &opus(spent));
        level += RATE * spent;
        if minute % 5 == 4 {
            meters.read(&0, &reading(at + 1, level.floor(), end));
        }
    }
    let before = meters.estimate(&0, UtcMs(resets - 1)).unwrap();
    assert!(!before.restarted);
    // $4 after the reset, at a quarter of a point.
    meters.spend(&0, UtcMs(resets + MIN), "claude-opus", &opus(4.0));
    let after = meters.estimate(&0, UtcMs(resets + 2 * MIN)).unwrap();
    assert!(after.restarted && after.is_estimate);
    assert!((after.exact - 1.0).abs() < 0.3, "{after:?}");
    assert_eq!((after.added, after.range), (after.whole, None));
    let over = UtcMs(resets + length);
    assert_eq!(meters.estimate_at(&0, over, false), Err(Down::Over));
}

/// Read at 97%, an estimate a little over it, and then nothing until after the reset: the old
/// window's number is not shown as the new one's (the review of 2026-12-23).
#[test]
fn an_estimate_of_the_window_that_was_read_ends_at_its_reset() {
    let mut meters = Meters::default();
    let length = 5 * HOUR_MS;
    meters.add(0u8, "short", None, length);
    let resets = 30 * HOUR_MS;
    let (mut level, mut end): (f64, i64) = (0.0, length);
    let mut last = 0;
    // Read for the last time 20 minutes before the reset.
    for minute in 0..30 * 60 - 20 {
        let at = minute * MIN;
        if at >= end {
            end += length;
            level = 0.0;
        }
        let spent = per_minute(at / HOUR_MS) * 4.0;
        meters.spend(&0, UtcMs(at), "claude-opus", &opus(spent));
        level += RATE * spent;
        if minute % 5 == 4 {
            meters.read(&0, &reading(at + 1, level.floor(), end));
            last = at + 1;
        }
    }
    meters.spend(&0, UtcMs(last + MIN), "claude-opus", &opus(2.0));
    let before = meters.estimate(&0, UtcMs(resets - 10 * MIN)).unwrap();
    assert!(before.is_estimate && !before.restarted, "{before:?}");
    assert!(last + STANDS_MS > resets);
    assert_eq!(before.until, UtcMs(resets), "{before:?}");
    // Nothing spent across it: the new window's, from nothing.
    let after = meters.estimate(&0, UtcMs(resets + MIN)).unwrap();
    assert!(after.restarted, "{after:?}");
    assert_eq!((after.whole, after.added), (0.0, 0.0));
    assert_eq!(after.until, UtcMs(last + STANDS_MS));
}

#[test]
fn a_limit_that_rose_with_nothing_spent_here_has_none() {
    let mut meters = one(None);
    let mut level: f64 = 0.0;
    for minute in 0..40 * 60 {
        let at = minute * MIN;
        // Something is spent here every other hour, and it rises all the time.
        if (minute / 60) % 2 == 0 && minute % 20 == 0 {
            meters.spend(&0, UtcMs(at), "claude-opus", &opus(0.5));
        }
        level += 0.03;
        if minute % 5 == 4 {
            meters.read(&0, &reading(at + 1, level.floor(), RESETS));
        }
    }
    meters.spend(&0, UtcMs(40 * HOUR_MS), "claude-opus", &opus(1.0));
    assert_eq!(
        meters.estimate(&0, UtcMs(40 * HOUR_MS + MIN)),
        Err(Down::Elsewhere)
    );
}

#[test]
fn no_rates_no_estimate() {
    let mut meters = one(None);
    meters.read(&0, &reading(0, 10.0, RESETS));
    meters.spend(&0, UtcMs(MIN), "claude-opus", &opus(1.0));
    assert_eq!(meters.estimate(&0, UtcMs(2 * MIN)), Err(Down::NoRates));
    assert_eq!(
        Meters::<u8>::default().estimate(&0, UtcMs(0)),
        Err(Down::Unknown)
    );
    assert_eq!(one(None).estimate(&0, UtcMs(0)), Err(Down::Unread));
}

#[test]
fn three_readings_well_under_it_stand_it_down_for_a_day_of_hours() {
    let mut meters = one(None);
    let level = steady(&mut meters, 0, 0, 30, 0.0).floor();
    let from = 30 * HOUR_MS;
    // Much is spent, and the limit does not move.
    for nth in 0..3 {
        let at = from + nth * 5 * MIN;
        meters.spend(&0, UtcMs(at), "claude-opus", &opus(20.0));
        assert!(meters.estimate(&0, UtcMs(at + MIN)).unwrap().whole >= level + 2.0);
        meters.read(&0, &reading(at + 2 * MIN, level, RESETS));
    }
    let then = from + 15 * MIN;
    meters.spend(&0, UtcMs(then), "claude-opus", &opus(1.0));
    assert_eq!(meters.estimate(&0, UtcMs(then + MIN)), Err(Down::Runaway));
    // Until 24 more hours were fitted.
    let level = steady(&mut meters, 0, then + MIN, 22, level);
    let later = then + MIN + 22 * HOUR_MS;
    assert_eq!(meters.estimate(&0, UtcMs(later)), Err(Down::Runaway));
    steady(&mut meters, 0, later, 3, level);
    let after = later + 3 * HOUR_MS;
    meters.spend(&0, UtcMs(after), "claude-opus", &opus(0.1));
    assert_ne!(meters.estimate(&0, UtcMs(after + 1)), Err(Down::Runaway));
}

/// Three readings in a row: one with no estimate to be judged by between two that are under
/// it breaks the row.
#[test]
fn a_reading_with_no_estimate_breaks_a_row_of_runaway_readings() {
    let mut meters = one(None);
    let level = steady(&mut meters, 0, 0, 30, 0.0).floor();
    let from = 30 * HOUR_MS;
    meters.spend(&0, UtcMs(from), "claude-opus", &opus(1.0));
    let high = Live {
        whole: level + 3.0,
        ..meters.estimate(&0, UtcMs(from + MIN)).unwrap()
    };
    assert!(high.is_estimate);
    let meter = &mut meters.meters.get_mut(&0).unwrap().meter;
    let mut read = |minute: i64, shown: Option<&Live>| {
        meter.read(&reading(from + minute * MIN, level, RESETS), None, shown);
        (meter.runaway, meter.held_until.is_some())
    };
    read(2, Some(&high));
    read(4, Some(&high));
    assert_eq!(read(6, None), (0, false));
    assert_eq!(read(8, Some(&high)), (1, false));
    // Three in a row do stand it down.
    read(10, Some(&high));
    assert_eq!(read(12, Some(&high)), (0, true));
}

#[test]
fn a_new_login_borrows_the_rates_of_the_same_limit_on_the_same_plan() {
    let mut meters = Meters::default();
    meters.add(0u8, "week", Some("max"), WEEK);
    meters.add(1, "week", Some("max"), WEEK);
    meters.add(2, "week", Some("pro"), WEEK);
    meters.add(3, "short", Some("max"), 5 * HOUR_MS);
    steady(&mut meters, 0, 0, 30, 0.0);
    let at = 30 * HOUR_MS;
    for key in [1, 2, 3] {
        meters.read(&key, &reading(at, 4.0, RESETS));
        meters.spend(&key, UtcMs(at + MIN), "claude-opus", &opus(2.0));
    }
    let now = UtcMs(at + 2 * MIN);
    let borrowed = meters.estimate(&1, now).unwrap();
    assert_eq!(
        (borrowed.basis, borrowed.rule),
        (Basis::Tier, Rule::PerModel)
    );
    // $2 at a quarter of a point, and a quarter of a point of carry.
    assert!((borrowed.exact - 4.75).abs() < 0.15, "{borrowed:?}");
    // Neither from another plan, nor from another limit.
    assert_eq!(meters.estimate(&2, now), Err(Down::NoRates));
    assert_eq!(meters.estimate(&3, now), Err(Down::NoRates));
    // Nor where the plan is not known.
    let mut unknown = Meters::default();
    unknown.add(0u8, "week", None, WEEK);
    unknown.add(1, "week", None, WEEK);
    steady(&mut unknown, 0, 0, 30, 0.0);
    unknown.read(&1, &reading(at, 4.0, RESETS));
    unknown.spend(&1, UtcMs(at + MIN), "claude-opus", &opus(2.0));
    assert_eq!(unknown.estimate(&1, now), Err(Down::NoRates));
}

#[test]
fn young_rates_are_its_own_on_fewer_hours() {
    let mut meters = one(None);
    steady(&mut meters, 0, 0, 12, 0.0);
    let last = last_of(0, 12);
    meters.spend(&0, UtcMs(last + 1), "claude-opus", &opus(1.0));
    let live = meters.estimate(&0, UtcMs(last + MIN)).unwrap();
    assert_eq!(live.basis, Basis::Young);
}

#[test]
fn the_carry_is_a_quarter_up_where_the_level_can_be() {
    let mut meters = one(None);
    steady(&mut meters, 0, 0, 30, 0.0);
    let carry = |meters: &Meters<u8>| {
        let meter = &meters.meters[&0].meter;
        let range = meter.range[Rule::PerModel.at()];
        (
            range,
            meter.sources[0].recent.back().unwrap().carry[Rule::PerModel.at()],
        )
    };
    let at = 31 * HOUR_MS;
    meters.read(&0, &reading(at, 10.0, RESETS));
    assert_eq!(carry(&meters), ((10.0, 11.0), 0.25));
    let rate = meters.meters[&0].meter.own.as_ref().unwrap().rates.models[0].1;
    // Dollars that move the range on by so many points: half of what they add.
    let moving = |points: f64| opus(2.0 * points / rate);
    meters.spend(&0, UtcMs(at + MIN), "claude-opus", &moving(0.6));
    meters.read(&0, &reading(at + 2 * MIN, 10.0, RESETS));
    let ((from, to), at_carry) = carry(&meters);
    assert!((from - 10.6).abs() < 1e-6 && to == 11.0, "{from} {to}");
    assert!((at_carry - 0.7).abs() < 1e-6);
    // More than the range has room for, and it did not move: it starts again.
    meters.spend(&0, UtcMs(at + 3 * MIN), "claude-opus", &moving(0.6));
    meters.read(&0, &reading(at + 4 * MIN, 10.0, RESETS));
    assert_eq!(carry(&meters), ((10.0, 11.0), 0.25));
    // A point up, after some of one: it is low in its point.
    meters.spend(&0, UtcMs(at + 5 * MIN), "claude-opus", &moving(0.3));
    meters.read(&0, &reading(at + 6 * MIN, 11.0, RESETS));
    let ((from, to), at_carry) = carry(&meters);
    assert!(from == 11.0 && (to - 11.3).abs() < 1e-6, "{from} {to}");
    assert!((at_carry - 0.075).abs() < 1e-6);
    // A fall starts it again.
    meters.read(&0, &reading(at + 7 * MIN, 3.0, RESETS));
    assert_eq!(carry(&meters).0, (3.0, 4.0));
}

#[test]
fn the_carry_goes_on_from_one_source_to_another() {
    let mut meters = one(None);
    steady(&mut meters, 0, 0, 30, 0.0);
    let at = 31 * HOUR_MS;
    meters.read(&0, &reading(at, 10.0, RESETS));
    let rate = meters.meters[&0].meter.own.as_ref().unwrap().rates.models[0].1;
    // Dollars that move the range on by 0.6 points: half of what they add.
    meters.spend(&0, UtcMs(at + MIN), "claude-opus", &opus(1.2 / rate));
    // The plugin reads next: the range the usage endpoint's reading began goes on in it.
    let plugin = Reading {
        source: "plugin",
        ..reading(at + 2 * MIN, 10.0, RESETS)
    };
    meters.read(&0, &plugin);
    let meter = &meters.meters[&0].meter;
    let (from, to) = meter.range[Rule::PerModel.at()];
    assert!((from - 10.6).abs() < 1e-6 && to == 11.0, "{from} {to}");
    let seen = meter.sources[1].recent.back().unwrap();
    assert!((seen.carry[Rule::PerModel.at()] - 0.7).abs() < 1e-6);
    // And an estimate built on the plugin's reading carries it.
    meters.spend(&0, UtcMs(at + 3 * MIN), "claude-opus", &opus(0.0001));
    let live = meters.estimate(&0, UtcMs(at + 4 * MIN)).unwrap();
    assert!(live.exact - 10.0 >= 0.7 - 1e-6, "{live:?}");
}

#[test]
fn the_range_comes_once_enough_misses_are_known_and_holds_the_estimate() {
    let mut meters = one(None);
    steady(&mut meters, 0, 0, 40, 0.0);
    let last = last_of(0, 40);
    meters.spend(&0, UtcMs(last + MIN), "claude-opus", &opus(2.0));
    let live = meters.estimate(&0, UtcMs(last + 5 * MIN)).unwrap();
    let (low, high) = live.range.unwrap();
    assert!(low <= live.whole && live.whole <= high, "{live:?}");
    assert!(low >= live.reading.floor() && high <= 100.0);
    // None at an age that it was never read at.
    let mut sparse = one(None);
    sparse.read(&0, &reading(0, 1.0, RESETS));
    assert_eq!(sparse.meters[&0].meter.sources[0].misses[0].len(), 0);
}

#[test]
fn each_rule_fits_what_it_can_tell_apart() {
    let mut meters = one(None);
    let mut level: f64 = 0.0;
    // Output takes eight times what cache reads do, dollar for dollar.
    for minute in 0..30 * 60 {
        let at = minute * MIN;
        let more = per_minute(minute / 60 / 2) * 10.0;
        let (reads, output) = match (minute / 60) % 2 {
            0 => (0.2 * more, 0.0),
            _ => (0.0, 0.05 * more),
        };
        meters.spend(
            &0,
            UtcMs(at),
            "claude-opus",
            &[0.0, output, reads, 0.0, 0.0],
        );
        level += 0.1 * reads + 0.8 * output;
        if minute % 5 == 4 {
            meters.read(&0, &reading(at + 1, level.floor(), RESETS));
        }
    }
    let own = meters.meters[&0].meter.own.clone().unwrap();
    let [reads, _, output] = own.rates.kinds;
    assert!(output > 4.0 * reads, "{own:?}");
    assert!(own.share.unwrap() > 0.5, "{own:?}");
}

#[test]
fn ages_are_matched_by_their_ratio() {
    assert_eq!(age_place(0), 0);
    assert_eq!(age_place(MIN), 0);
    assert_eq!(age_place(3 * MIN), 1);
    assert_eq!(age_place(4 * MIN), 2);
    assert_eq!(age_place(7 * MIN), 2);
    assert_eq!(age_place(8 * MIN), 3);
    assert_eq!(age_place(50 * MIN), 6);
    assert_eq!(age_place(5 * HOUR_MS), 6);
}
