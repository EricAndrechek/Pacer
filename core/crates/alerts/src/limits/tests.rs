use pacer_domain::settings::SettingName;
use serde_json::json;

use super::*;
use crate::testing::*;
use crate::{DAY_MS, Level};

/// The end of the window that the tests begin in.
const END: UtcMs = UtcMs(NOON.0 + 3 * DAY_MS);
const NEXT: UtcMs = UtcMs(END.0 + WEEK_MS);

fn in_window(minute: i64, percent: f64) -> Limit {
    week(level(minute, percent, Some(END)))
}

fn hit(percent: u8, threshold: u8) -> Vec<String> {
    vec![format!(
        "7-day usage hit {percent}% (threshold {threshold}%)."
    )]
}

#[test]
fn it_says_a_percentage_when_it_is_reached_and_once() {
    let mut told = Told::with(&[at_percent("week", &[75, 90])]);
    for (minute, (percent, said)) in (0..).zip([
        (50.0, vec![]),
        (85.0, hit(85, 75)),
        (92.0, hit(92, 90)),
        (95.0, vec![]),
        // The server may take some of it back.
        (80.0, vec![]),
        (91.0, vec![]),
    ]) {
        assert_eq!(told.hears(&in_window(minute, percent)), said, "{percent}");
    }
}

#[test]
fn the_first_time_it_only_sees_where_it_stands() {
    let mut told = Told::with(&[at_percent("week", &[75, 90])]);
    assert!(told.hears(&in_window(0, 95.0)).is_empty());
    assert!(told.hears(&in_window(1, 96.0)).is_empty());
}

/// The limits of years come in one after the other, of which the last ones may be of a window
/// that is open.
#[test]
fn an_import_is_no_news() {
    let mut told = Told::with(&[at_percent("week", &[75])]);
    for (minute, percent) in [(-5000, 40.0), (-200, 60.0), (-100, 80.0), (-1, 70.0)] {
        let say = told.judge(minutes(0), &[in_window(minute, percent)], None);
        assert!(say.post.is_empty(), "{minute}");
    }
    assert_eq!(told.hears(&in_window(1, 80.0)), hit(80, 75));
}

#[test]
fn nothing_is_read_twice_and_nothing_backwards() {
    let mut told = Told::with(&[at_percent("week", &[75])]);
    told.hears(&in_window(5, 50.0));
    assert!(told.hears(&in_window(5, 80.0)).is_empty());
    assert!(told.hears(&in_window(3, 80.0)).is_empty());
    assert_eq!(told.hears(&in_window(6, 80.0)), hit(80, 75));
}

#[test]
fn of_several_at_once_it_says_the_highest_and_is_done_with_the_others() {
    let mut told = Told::with(&[at_percent("week", &[50, 90])]);
    told.hears(&in_window(0, 40.0));
    assert_eq!(told.hears(&in_window(1, 95.0)), hit(95, 90));
    told.hears(&in_window(2, 45.0));
    assert!(told.hears(&in_window(3, 60.0)).is_empty());
}

#[test]
fn accounts_and_limits_are_apart() {
    let mut told = Told::with(&[at_percent("week", &[75]), at_percent("hours", &[75])]);
    let of = |minute, percents: [f64; 3]| {
        let read = |percent| level(minute, percent, Some(END));
        let other = Limit {
            account: Some(account("two")),
            account_label: Some("Two".into()),
            ..week(read(percents[2]))
        };
        [week(read(percents[0])), hours(read(percents[1])), other]
    };
    told.judge(minutes(0), &of(0, [60.0, 60.0, 60.0]), None);
    let say = told.judge(minutes(1), &of(1, [70.0, 80.0, 60.0]), None);
    assert_eq!(say.post.len(), 1);
    assert_eq!(say.post[0].title, "Pacer rate-limit warning");
    assert_eq!(say.post[0].body, "5-hour usage hit 80% (threshold 75%).");
    assert!(!say.post[0].is_quiet);
    let pressed = told.memory.mute(&say.post[0].id, minutes(1));
    assert!(pressed.is_some() && pressed == say.post[0].mute);
    let say = told.judge(minutes(2), &of(2, [80.0, 81.0, 80.0]), None);
    let bodies: Vec<_> = say.post.iter().map(|it| &*it.body).collect();
    assert_eq!(
        bodies,
        [
            "7-day usage hit 80% (threshold 75%).",
            "7-day · Two usage hit 80% (threshold 75%)."
        ]
    );
    assert_ne!(say.post[0].id, say.post[1].id);
}

#[test]
fn what_was_reached_while_it_was_closed_is_said_and_after_that_not_again() {
    let mut told = Told::with(&[at_percent("week", &[75, 90])]);
    told.hears(&in_window(0, 60.0));
    assert_eq!(told.hears(&in_window(1, 80.0)), hit(80, 75));
    told.restart();
    assert_eq!(told.hears(&in_window(10, 94.0)), hit(94, 90));
    told.restart();
    assert!(told.hears(&in_window(20, 70.0)).is_empty());
    assert!(told.hears(&in_window(21, 95.0)).is_empty());
}

#[test]
fn a_memory_that_nobody_can_read_is_none() {
    let mut told = Told::with(&[at_percent("week", &[75])]);
    told.hears(&in_window(0, 60.0));
    told.memory = Memory::read(b"{\"limits\":12}");
    assert_eq!(told.memory, Memory::default());
    assert!(told.hears(&in_window(1, 80.0)).is_empty());
}

#[test]
fn after_a_time_without_a_reading_it_says_since_when() {
    for (minutes_apart, seconds, said) in [
        (
            2 * 24 * 60,
            0,
            "7-day usage reached 99% while Pacer wasn't reading (40%, 2 days ago).",
        ),
        (5, 0, "7-day usage hit 99% (threshold 90%)."),
        (30, 0, "7-day usage hit 99% (threshold 90%)."),
        (
            30,
            1,
            "7-day usage reached 99% while Pacer wasn't reading (40%, 30 min ago).",
        ),
    ] {
        let mut told = Told::with(&[at_percent("week", &[50, 75, 90])]);
        told.hears(&in_window(0, 40.0));
        let mut late = in_window(minutes_apart, 99.0);
        late.level.at.0 += seconds * 1000;
        assert_eq!(told.hears(&late), [said]);
    }
}

#[test]
fn where_nobody_said_anything_only_a_limit_for_everything_is_told_of() {
    let mut told = Told::with(&[]);
    let of_model = |minute, percent| Limit {
        names: vec!["week|Large|".into()],
        label: "Large".into(),
        ..in_window(minute, percent)
    };
    told.judge(minutes(0), &[in_window(0, 40.0), of_model(0, 40.0)], None);
    let say = told.judge(minutes(1), &[in_window(1, 99.0), of_model(1, 99.0)], None);
    assert_eq!(say.post.len(), 1);
    assert_eq!(say.post[0].body, "7-day usage hit 99% (threshold 75%).");
}

#[test]
fn an_alert_that_is_off_says_nothing_and_one_whose_limit_is_gone_waits() {
    let (name, _) = at_percent("week", &[]);
    let mut told = Told::with(&[(name, json!({ "on": false, "at": [75] }))]);
    told.hears(&in_window(0, 40.0));
    assert!(told.hears(&in_window(1, 99.0)).is_empty());

    let mut told = Told::with(&[at_percent("week|Large|", &[75])]);
    let large = |minute, percent| Limit {
        names: vec!["week|Large|".into()],
        label: "Large".into(),
        ..in_window(minute, percent)
    };
    told.hears(&large(0, 70.0));
    assert!(told.judge(minutes(5), &[], None).post.is_empty());
    let said = told.hears(&large(10, 80.0));
    assert_eq!(said, ["Large usage hit 80% (threshold 75%)."]);
    assert!(told.hears(&large(11, 85.0)).is_empty());
}

#[test]
fn a_notice_goes_when_its_limit_is_reset_and_what_comes_is_told_again() {
    let mut told = Told::with(&[at_percent("week", &[75])]);
    told.hears(&in_window(0, 70.0));
    let end = (END.0 - NOON.0) / MINUTE_MS;
    let say = told.judge(minutes(end - 20), &[in_window(end - 20, 80.0)], None);
    let id = say.post[0].id.clone();
    assert_eq!(told.memory.showing(), std::slice::from_ref(&id));
    assert_eq!(told.memory.next_over(), Some(UtcMs(END.0 + GRACE_MS)));

    // Nothing new was read, but it is over. Not at once: clocks differ.
    let over = |minute| [in_window(end - 20, 80.0), week(level(minute, 0.0, None))];
    let say = told.judge(UtcMs(END.0 + 59_000), &over(end)[..1], None);
    assert!(say.withdraw.is_empty());
    let mut later = Told { ..told };
    let say = later.judge(UtcMs(END.0 + 60_000), &over(end)[..1], None);
    assert_eq!(say.withdraw, [id]);

    // It filled again within minutes.
    let said = later.hears(&week(level(end + 9, 80.0, Some(NEXT))));
    assert_eq!(said, hit(80, 75));
    // And stays, where nobody says when it ends.
    let say = later.judge(minutes(end + 20), &[], None);
    assert!(say.withdraw.is_empty());
}

#[test]
fn a_moment_that_is_a_little_different_each_time_is_the_same_window() {
    let mut told = Told::with(&[at_percent("week", &[75])]);
    told.hears(&in_window(0, 70.0));
    assert_eq!(told.hears(&in_window(1, 80.0)), hit(80, 75));
    for (minute, off) in [(2, 412), (3, -300), (4, 59_000)] {
        let resets = Some(UtcMs(END.0 + off));
        told.hears(&week(level(minute, 60.0, resets)));
        let again = week(level(minute, 80.0, resets));
        assert!(told.hears(&again).is_empty());
    }
    // Some sources do not know the moment.
    told.hears(&week(level(10, 60.0, None)));
    assert!(told.hears(&in_window(11, 90.0)).is_empty());
}

/// Reset at some time in the night, and somebody else used it since, or this very account
/// elsewhere.
#[test]
fn what_was_reset_while_nobody_looked_is_not_told_of() {
    let reset = (SettingName::AlertReset, json!({ "on": true }));
    let end = (END.0 - NOON.0) / MINUTE_MS;
    for percent in [3.0, 80.0] {
        let mut told = Told::with(&[at_percent("week", &[75]), reset.clone()]);
        told.hears(&in_window(0, 70.0));
        told.hears(&in_window(end - 60, 90.0));
        let now = week(level(end + 8 * 60, percent, Some(NEXT)));
        let say = told.judge(now.level.at, std::slice::from_ref(&now), None);
        assert!(say.post.is_empty(), "{say:?}");
        assert_eq!(say.withdraw.len(), 1);
        // What comes from then on is.
        if percent < 75.0 {
            assert_eq!(
                told.hears(&week(level(end + 8 * 60 + 5, 76.0, Some(NEXT)))),
                hit(76, 75)
            );
        }
    }
}

/// What was heard last before the computer slept is of a window that ended since.
#[test]
fn the_last_level_of_a_window_that_is_over_is_no_news() {
    let mut told = Told::with(&[at_percent("week", &[75])]);
    told.hears(&in_window(0, 70.0));
    let late = in_window(10, 80.0);
    let say = told.judge(UtcMs(END.0 + 5 * MINUTE_MS), &[late], None);
    assert!(say.post.is_empty());
}

#[test]
fn it_says_that_a_limit_is_back_where_somebody_waited_for_that() {
    let end = (END.0 - NOON.0) / MINUTE_MS;
    let reset = |before: f64, after: f64, resets: Option<UtcMs>, on: bool| {
        let mut told = Told::with(&[(SettingName::AlertReset, json!({ "on": on }))]);
        told.hears(&in_window(end - 10, before));
        let now = week(level(end + 1, after, resets));
        let say = told.judge(now.level.at, std::slice::from_ref(&now), None);
        assert!(say.post.iter().all(|it| it.is_quiet && it.mute.is_none()));
        assert!(
            told.hears(&Limit {
                level: Level {
                    at: minutes(end + 2),
                    ..now.level
                },
                ..now
            })
            .is_empty()
        );
        say.post.into_iter().next().map(|it| (it.title, it.body))
    };
    let title = || "Pacer 7-day limit reset".to_owned();
    assert_eq!(
        reset(100.0, 2.0, Some(NEXT), true),
        Some((
            title(),
            "You're back to 2%. Next reset in 7 days.".to_owned()
        ))
    );
    // A limit that begins with the first use says nothing of the next one before that.
    let back = Some((title(), "You're back to 0%.".to_owned()));
    assert_eq!(reset(100.0, 0.0, None, true), back);
    assert_eq!(reset(49.0, 0.0, Some(NEXT), true), None);
    assert_eq!(reset(100.0, 11.0, Some(NEXT), true), None);
    assert_eq!(reset(100.0, 2.0, Some(NEXT), false), None);
    // It is low, and it is the same window.
    assert_eq!(reset(100.0, 2.0, Some(END), true), None);
}

#[test]
fn a_muted_limit_is_quiet_until_it_is_reset() {
    let mut told = Told::with(&[at_percent("week", &[50, 75])]);
    told.hears(&in_window(0, 40.0));
    let say = told.judge(minutes(1), &[in_window(1, 60.0)], None);
    let id = say.post[0].id.clone();

    let (name, until) = told.memory.mute(&id, minutes(2)).unwrap();
    assert_eq!(until, UtcMs(END.0 + GRACE_MS));
    assert_eq!(name.key(), "alerts.muted_until/agent-a/acme%2Fone/week");
    assert_eq!(told.memory.mute("another", minutes(2)), None);
    let settings = [
        at_percent("week", &[50, 75]),
        (name.clone(), json!(until.0)),
    ];
    told.wants = wants(&settings);
    assert!(told.hears(&in_window(3, 80.0)).is_empty());

    // The next window is another matter, though the minute is not over.
    let next = week(Level {
        at: UtcMs(END.0 + 5_000),
        percent: 60.0,
        resets: Some(NEXT),
    });
    told.memory.limits[0].level.at = UtcMs(END.0 - 60_000);
    let say = told.judge(next.level.at, &[next], None);
    assert_eq!(say.post.len(), 1);
    assert_eq!(say.unmute, std::slice::from_ref(&name));

    // Somebody took the mute back.
    let mut told = Told::with(&[at_percent("week", &[75]), (name, json!(null))]);
    told.hears(&in_window(0, 40.0));
    assert_eq!(told.hears(&in_window(1, 80.0)), hit(80, 75));
}

#[test]
fn a_limit_without_a_reset_is_muted_and_told_of_for_its_length() {
    let mut told = Told::with(&[at_percent("week", &[75])]);
    let at = |minute, percent| week(level(minute, percent, None));
    told.hears(&at(0, 70.0));
    let say = told.judge(minutes(1), &[at(1, 80.0)], None);
    let (_, until) = told.memory.mute(&say.post[0].id, minutes(1)).unwrap();
    assert_eq!(until.0, minutes(1).0 + WEEK_MS);
    // It stays until somebody takes it away.
    assert!(
        told.judge(UtcMs(NOON.0 + 30 * DAY_MS), &[], None)
            .withdraw
            .is_empty()
    );
    told.hears(&at(5, 70.0));
    assert!(told.hears(&at(6, 80.0)).is_empty());
    let later = (WEEK_MS / MINUTE_MS) + 2;
    told.hears(&at(later, 70.0));
    assert_eq!(told.hears(&at(later + 1, 80.0)), hit(80, 75));
}

/// The server only numbered it, and then somebody named it.
#[test]
fn a_limit_that_gets_its_name_keeps_what_was_said_of_it() {
    let (number, name) = ("week|1234|", "week|Large|");
    let of = |names: &[&str], minute, percent| Limit {
        names: names.iter().map(|it| (*it).to_owned()).collect(),
        label: "Large".into(),
        ..in_window(minute, percent)
    };
    let mut told = Told::with(&[at_percent(number, &[50, 75])]);
    told.hears(&of(&[number], 0, 40.0));
    let say = told.judge(minutes(1), &[of(&[number], 1, 60.0)], None);
    let id = say.post[0].id.clone();
    // It is not told again, and what is told next takes the place of that.
    assert!(told.hears(&of(&[name, number], 2, 61.0)).is_empty());
    let say = told.judge(minutes(3), &[of(&[name, number], 3, 80.0)], None);
    assert_eq!(say.post[0].id, id);
    assert_eq!(told.memory.names(&agent()).collect::<Vec<_>>(), [name]);

    // What is said of the name counts more, however old, and else what was said last.
    for (settings, is_told) in [
        (
            vec![at_percent(name, &[]), at_percent(number, &[50])],
            false,
        ),
        (
            vec![at_percent("week|9|", &[]), at_percent(number, &[50])],
            true,
        ),
        (
            vec![at_percent(number, &[50]), at_percent("week|9|", &[])],
            false,
        ),
    ] {
        let mut told = Told::with(&settings);
        let all = [name, number, "week|9|"];
        told.hears(&of(&all, 0, 40.0));
        let said = told.hears(&of(&all, 1, 60.0));
        assert_eq!(!said.is_empty(), is_told, "{settings:?}");
    }
}

#[test]
fn two_that_turn_out_to_be_one_are_one_from_then_on() {
    let (number, name) = ("week|1234|", "week|Large|");
    let mut told = Told::with(&[at_percent(number, &[75]), at_percent(name, &[75])]);
    let of = |names: &[&str], minute, percent| Limit {
        names: names.iter().map(|it| (*it).to_owned()).collect(),
        ..in_window(minute, percent)
    };
    told.judge(
        minutes(0),
        &[of(&[number], 0, 70.0), of(&[name], 0, 70.0)],
        None,
    );
    told.judge(
        minutes(1),
        &[of(&[number], 1, 80.0), of(&[name], 0, 70.0)],
        None,
    );
    assert!(told.hears(&of(&[name, number], 2, 81.0)).is_empty());
    assert_eq!(told.memory.limits.len(), 1);
}

#[test]
fn only_what_was_told_has_to_be_written_down_at_once() {
    let mut told = Told::with(&[at_percent("week", &[75])]);
    told.hears(&in_window(0, 60.0));
    let before = told.memory.clone();
    told.hears(&in_window(1, 70.0));
    assert!(told.memory.has_told_as(&before) && told.memory != before);
    told.hears(&in_window(2, 80.0));
    assert!(!told.memory.has_told_as(&before));
}

#[test]
fn a_limit_that_nobody_hears_of_any_more_is_forgotten() {
    let mut told = Told::with(&[]);
    told.hears(&in_window(0, 60.0));
    told.judge(UtcMs(NOON.0 + 89 * DAY_MS), &[], None);
    assert_eq!(told.memory.limits.len(), 1);
    told.judge(UtcMs(NOON.0 + 90 * DAY_MS), &[], None);
    assert!(told.memory.limits.is_empty());
}

fn estimated(minute: i64, percent: f64, estimate: f64) -> Limit {
    Limit {
        estimate: Some(estimate),
        ..in_window(minute, percent)
    }
}

fn by_estimates(on: bool) -> (SettingName, serde_json::Value) {
    (SettingName::AlertEstimates, json!({ "on": on }))
}

fn estimate_of(percent: u8, threshold: u8) -> Vec<String> {
    vec![format!(
        "7-day usage is estimated at {percent}% (threshold {threshold}%)."
    )]
}

/// What is said of `limit` a few minutes after it was read.
fn later(told: &mut Told, limit: &Limit) -> Vec<String> {
    let now = UtcMs(limit.level.at.0 + 3 * MINUTE_MS);
    let say = told.judge(now, std::slice::from_ref(limit), None);
    say.post.into_iter().map(|notice| notice.body).collect()
}

#[test]
fn an_estimate_is_judged_only_where_somebody_asked() {
    let mut told = Told::with(&[at_percent("week", &[75, 90])]);
    told.hears(&in_window(0, 70.0));
    assert!(later(&mut told, &estimated(0, 70.0, 80.0)).is_empty());

    let mut told = Told::with(&[at_percent("week", &[75, 90]), by_estimates(false)]);
    told.hears(&in_window(0, 70.0));
    assert!(later(&mut told, &estimated(0, 70.0, 80.0)).is_empty());

    let mut told = Told::with(&[at_percent("week", &[75, 90]), by_estimates(true)]);
    told.hears(&in_window(0, 70.0));
    assert_eq!(
        later(&mut told, &estimated(0, 70.0, 80.0)),
        estimate_of(80, 75)
    );
    // Of several, the highest, and once.
    assert_eq!(
        later(&mut told, &estimated(0, 70.0, 95.0)),
        estimate_of(95, 90)
    );
    assert!(later(&mut told, &estimated(0, 70.0, 96.0)).is_empty());
}

#[test]
fn a_line_is_said_once_whether_an_estimate_or_a_reading_crossed_it_first() {
    let mut told = Told::with(&[at_percent("week", &[75, 90]), by_estimates(true)]);
    told.hears(&in_window(0, 70.0));
    assert_eq!(
        later(&mut told, &estimated(0, 70.0, 76.0)),
        estimate_of(76, 75)
    );
    assert!(told.hears(&in_window(5, 77.0)).is_empty(), "the reading");
    // The other way round.
    assert_eq!(told.hears(&in_window(10, 91.0)), hit(91, 90));
    assert!(later(&mut told, &estimated(10, 91.0, 93.0)).is_empty());
    // And after a restart.
    told.restart();
    assert!(told.hears(&in_window(15, 93.0)).is_empty());
}

#[test]
fn an_estimate_that_the_next_reading_puts_lower_is_no_fall() {
    let mut told = Told::with(&[at_percent("week", &[75, 90]), by_estimates(true)]);
    told.hears(&in_window(0, 70.0));
    assert_eq!(
        later(&mut told, &estimated(0, 70.0, 92.0)),
        estimate_of(92, 90)
    );
    // The reading says a little less: nothing was reset, and nothing is said again.
    assert!(told.hears(&in_window(5, 89.0)).is_empty());
    assert!(
        later(&mut told, &in_window(5, 89.0)).is_empty(),
        "none yet is no stand-down"
    );
    assert!(told.hears(&in_window(10, 91.0)).is_empty());
    // The next window is told of again.
    assert!(told.hears(&week(level(20, 2.0, Some(NEXT)))).is_empty());
    let next = |percent, estimate| Limit {
        estimate: Some(estimate),
        ..week(level(20, percent, Some(NEXT)))
    };
    assert_eq!(later(&mut told, &next(2.0, 76.0)), estimate_of(76, 75));
}

#[test]
fn an_estimate_of_a_window_that_ended_waits_for_a_reading() {
    let mut told = Told::with(&[at_percent("week", &[75]), by_estimates(true)]);
    let ended = |percent, estimate| Limit {
        estimate: Some(estimate),
        ..week(level(0, percent, Some(minutes(2))))
    };
    told.hears(&ended(70.0, 70.0));
    assert!(later(&mut told, &ended(70.0, 80.0)).is_empty());
}

/// An estimate that turns out wrong does not keep a line from the readings: once readings come
/// in well under it, the reading that comes to it is told of, once, and no estimate tells of it
/// again (the review of the live estimate, 2026-12-23).
#[test]
fn a_line_that_an_estimate_got_wrong_is_told_when_a_reading_comes_to_it() {
    let mut told = Told::with(&[at_percent("week", &[75, 90]), by_estimates(true)]);
    told.hears(&in_window(0, 80.0));
    assert_eq!(
        later(&mut told, &estimated(0, 80.0, 90.0)),
        estimate_of(90, 90)
    );
    // Three readings well under it, and the estimate stands down.
    for minute in [5, 10, 15] {
        assert!(told.hears(&in_window(minute, 85.0)).is_empty(), "{minute}");
        assert!(
            later(&mut told, &estimated(minute, 85.0, 90.0)).is_empty(),
            "{minute}"
        );
    }
    let down = Limit {
        estimate_down: true,
        ..in_window(15, 85.0)
    };
    assert!(later(&mut told, &down).is_empty());
    told.restart();
    // A reading crosses it: told, once, whichever says it next.
    assert_eq!(told.hears(&in_window(20, 91.0)), hit(91, 90));
    assert!(told.hears(&in_window(25, 92.0)).is_empty());
    assert!(later(&mut told, &estimated(25, 92.0, 94.0)).is_empty());
}

/// A reading a point under what an estimate told of may be the same level, read low: only the
/// estimate standing down doubts it then.
#[test]
fn a_line_that_an_estimate_told_of_is_doubted_once_the_estimate_stands_down() {
    let mut told = Told::with(&[at_percent("week", &[90]), by_estimates(true)]);
    told.hears(&in_window(0, 85.0));
    assert_eq!(
        later(&mut told, &estimated(0, 85.0, 91.0)),
        estimate_of(91, 90)
    );
    assert!(told.hears(&in_window(5, 89.0)).is_empty());
    let down = Limit {
        estimate_down: true,
        ..in_window(5, 89.0)
    };
    assert!(later(&mut told, &down).is_empty());
    assert_eq!(told.hears(&in_window(10, 90.0)), hit(90, 90));

    // Nor where nobody wants alerts by estimates any more.
    let mut told = Told::with(&[at_percent("week", &[90]), by_estimates(true)]);
    told.hears(&in_window(0, 85.0));
    later(&mut told, &estimated(0, 85.0, 91.0));
    told.wants = wants(&[at_percent("week", &[90]), by_estimates(false)]);
    assert!(told.hears(&in_window(5, 89.0)).is_empty());
    assert_eq!(told.hears(&in_window(10, 90.0)), hit(90, 90));
}
