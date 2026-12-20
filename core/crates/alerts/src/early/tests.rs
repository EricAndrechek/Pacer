use pacer_domain::settings::SettingName;
use serde_json::json;

use super::*;
use crate::DAY_MS;
use crate::testing::*;

const FAR: UtcMs = UtcMs(NOON.0 + 3 * DAY_MS);

/// Hears levels of `(minute, percent, when it is reset)` and tells what is said of them.
fn heard(of: fn(Level) -> Limit, levels: &[(i64, f64, Option<UtcMs>)]) -> Vec<String> {
    let mut told = Told::with(&[at_percent("week", &[]), at_percent("hours", &[])]);
    let said = levels.iter().flat_map(|(minute, percent, resets)| {
        let level = level(*minute, *percent, *resets);
        told.hears(&of(level))
    });
    said.collect()
}

fn is_early(of: fn(Level) -> Limit, levels: &[(i64, f64, Option<UtcMs>)]) -> bool {
    !heard(of, levels).is_empty()
}

#[test]
fn a_fall_that_stays_is_a_reset() {
    let far = Some(FAR);
    let said = heard(
        week,
        &[
            (0, 60.0, far),
            (5, 0.0, far),
            (10, 0.0, far),
            (15, 0.0, far),
        ],
    );
    assert_eq!(
        said,
        ["Usage went from 60% to 0% before the scheduled reset, which hasn't moved."]
    );
    // The level before can be from hours ago, as long as it is of the same window.
    let levels = [(-200, 60.0, far), (5, 0.0, far), (10, 0.0, far)];
    assert!(is_early(week, &levels));
    // With hours to go it is as early as with days.
    let soon = Some(minutes(10 * 60));
    let levels = [(0, 60.0, soon), (5, 0.0, soon), (10, 0.0, soon)];
    assert!(is_early(week, &levels));
    // The moment differs a little each time.
    let off = |seconds: i64| Some(UtcMs(FAR.0 + seconds * 1000));
    let levels = [
        (0, 60.0, far),
        (5, 0.0, off(3)),
        (10, 0.0, off(-2)),
        (15, 0.0, off(1)),
    ];
    assert!(is_early(week, &levels));
}

#[test]
fn what_is_no_reset_before_its_time() {
    let (far, next) = (Some(FAR), Some(UtcMs(FAR.0 + WEEK_MS)));
    let soon = Some(minutes(7));
    for (what, levels) in [
        (
            "it was reset when it was due",
            vec![(0, 60.0, far), (5, 0.0, next), (10, 0.0, next)],
        ),
        (
            "it was one wrong answer",
            vec![
                (0, 60.0, far),
                (5, 0.0, far),
                (6, 58.0, far),
                (11, 61.0, far),
            ],
        ),
        (
            "nobody looked for long enough",
            vec![(0, 60.0, far), (5, 0.0, far)],
        ),
        (
            "it was not much",
            vec![(0, 12.0, far), (5, 0.0, far), (10, 0.0, far)],
        ),
        (
            "nothing said when it was due",
            vec![(0, 60.0, None), (5, 0.0, None), (10, 0.0, None)],
        ),
        (
            "it was due in a moment",
            vec![(5, 60.0, soon), (6, 0.0, None), (11, 0.0, None)],
        ),
    ] {
        assert!(!is_early(week, &levels), "{what}");
    }
    // Nor was it when the last level of a week is from a little before its end.
    let soon = Some(minutes(29));
    let levels = [(0, 60.0, soon), (5, 0.0, soon), (10, 0.0, soon)];
    assert!(!is_early(week, &levels));
    // Half a minute apart.
    let mut told = Told::with(&[]);
    for (second, percent) in [(0, 60.0), (30, 0.0), (60, 0.0)] {
        let mut read = level(0, percent, far);
        read.at.0 += second * 1000;
        assert!(told.hears(&week(read)).is_empty());
    }
}

/// Nobody can have used a reset of their own there, and there is nobody to compare with.
#[test]
fn of_a_limit_without_an_account_it_is_the_providers_doing() {
    let far = Some(FAR);
    let of_nobody = |level| Limit {
        account: None,
        ..week(level)
    };
    let said = heard(of_nobody, &[(0, 60.0, far), (5, 0.0, far), (10, 0.0, far)]);
    assert_eq!(
        said,
        [
            "The provider appears to have reset limits ahead of schedule — 7-day usage dropped \
          from 60% to 0% without your reset day moving. You've got headroom again."
        ]
    );
}

#[test]
fn a_moment_that_is_taken_away_is_the_providers_doing() {
    let far = Some(FAR);
    let said = heard(week, &[(0, 60.0, far), (5, 0.0, None), (10, 0.0, None)]);
    assert_eq!(
        said,
        [
            "Acme appears to have reset limits ahead of schedule — 7-day usage dropped from 60% \
          to 0% without your reset day moving. You've got headroom again."
        ]
    );
    // It takes less of a long limit than of a short one, which has no such moment while
    // nobody uses it.
    let levels = [(0, 17.0, far), (5, 0.0, None), (10, 0.0, None)];
    assert!(is_early(week, &levels));
    let end = Some(minutes(4 * 60));
    let levels = [(0, 17.0, end), (5, 0.0, None), (10, 0.0, None)];
    assert!(!is_early(hours, &levels));
    let said = heard(hours, &[(0, 60.0, end), (5, 0.0, None), (10, 0.0, None)]);
    assert!(said[0].starts_with("Usage went from 60%"), "{said:?}");
}

#[test]
fn it_ends_what_was_said_of_the_limit_and_is_said_once() {
    let far = Some(FAR);
    let mut told = Told::with(&[at_percent("week", &[75])]);
    told.hears(&week(level(0, 70.0, far)));
    let say = told.judge(minutes(1), &[week(level(1, 80.0, far))], None);
    let (id, (name, until)) = (
        say.post[0].id.clone(),
        told.memory.mute(&say.post[0].id, minutes(1)).unwrap(),
    );
    told.wants = wants(&[at_percent("week", &[75]), (name.clone(), json!(until.0))]);
    told.hears(&week(level(5, 0.0, far)));
    let say = told.judge(minutes(10), &[week(level(10, 1.0, far))], None);
    assert_eq!(say.unmute, [name]);
    // In the place of the warning.
    assert_eq!((say.post[0].id.clone(), say.withdraw), (id, vec![]));
    assert!(say.post[0].is_quiet && say.post[0].mute.is_none());

    told.wants = wants(&[at_percent("week", &[75])]);
    told.restart();
    assert_eq!(told.hears(&week(level(60, 80.0, far))).len(), 1);
    for (minute, percent) in [(65, 0.0), (70, 0.0), (75, 0.0)] {
        assert!(told.hears(&week(level(minute, percent, far))).is_empty());
    }
}

#[test]
fn only_of_the_account_in_use_and_only_if_somebody_wants_it() {
    let far = Some(FAR);
    let levels = [level(0, 60.0, far), level(5, 0.0, far), level(10, 0.0, far)];
    let mut told = Told::with(&[(SettingName::AlertEarlyReset, json!({ "on": false }))]);
    assert!(
        levels
            .iter()
            .all(|level| told.hears(&week(*level)).is_empty())
    );
    let mut told = Told::with(&[]);
    let other = |level| Limit {
        is_in_front: false,
        ..week(level)
    };
    assert!(
        levels
            .iter()
            .all(|level| told.hears(&other(*level)).is_empty())
    );
}

/// Levels of an hour around a fall, `(minutes from it, percent)`.
fn near(levels: &[(i64, f64)]) -> Vec<Level> {
    let levels = levels.iter();
    levels
        .map(|(minute, percent)| level(*minute, *percent, Some(FAR)))
        .collect()
}

#[test]
fn another_account_says_whether_it_stayed_up() {
    for (levels, says) in [
        (vec![(-20, 40.0), (5, 41.0)], Testimony::StayedUp),
        (vec![(5, 41.0), (-20, 40.0)], Testimony::StayedUp),
        (vec![(-20, 40.0), (5, 20.0)], Testimony::StayedUp),
        (vec![(-20, 40.0)], Testimony::Awaited),
        (vec![(-20, 40.0), (5, 3.0)], Testimony::Nothing),
        (vec![(-20, 9.0), (5, 9.0)], Testimony::Nothing),
        (vec![(-61, 40.0), (5, 41.0)], Testimony::Nothing),
        (vec![], Testimony::Nothing),
        (vec![(-40, 50.0), (-10, 2.0), (5, 3.0)], Testimony::Nothing),
        (vec![(-20, 40.0), (61, 41.0)], Testimony::Awaited),
    ] {
        assert_eq!(testimony(&near(&levels), NOON), says, "{levels:?}");
    }
}

fn elsewhere(is_same: bool, levels: &[(i64, f64)]) -> Elsewhere {
    Elsewhere {
        is_same,
        length_ms: WEEK_MS,
        levels: near(levels),
    }
}

#[test]
fn what_the_others_did_says_whose_doing_it_was() {
    let fell = |minute| {
        let before = minute - 5;
        elsewhere(true, &[(before, 40.0), (minute, 0.0), (minute + 5, 1.0)])
    };
    let up = || elsewhere(true, &[(-20, 40.0), (5, 41.0)]);
    let awaited = || elsewhere(true, &[(-20, 40.0)]);
    let soon = minutes(10);
    for (others, now, cause) in [
        (vec![fell(-59)], soon, Cause::Provider),
        (vec![fell(59), up()], soon, Cause::Provider),
        (vec![fell(61), up()], soon, Cause::Owner),
        (vec![up()], soon, Cause::Owner),
        (vec![], soon, Cause::Unclear),
        (vec![awaited()], soon, Cause::Undecided),
        (vec![awaited()], minutes(20), Cause::Unclear),
        // Another limit of the same account tells of a fall, and of nothing else.
        (
            vec![elsewhere(false, &[(-20, 40.0), (5, 41.0)])],
            soon,
            Cause::Unclear,
        ),
    ] {
        assert_eq!(decide(NOON, &others, now), cause, "{others:?}");
    }
}

#[test]
fn a_smaller_level_elsewhere_is_no_fall() {
    for levels in [
        // A larger plan.
        [(-5, 100.0), (0, 5.0), (5, 5.0)],
        [(-5, 9.0), (0, 0.0), (5, 0.0)],
        // One wrong answer.
        [(-5, 60.0), (0, 0.0), (5, 61.0)],
    ] {
        assert_eq!(falls(&elsewhere(true, &levels)), [], "{levels:?}");
    }
    let mut over = elsewhere(true, &[(-5, 60.0), (0, 0.0), (5, 0.0)]);
    assert_eq!(falls(&over), [NOON]);
    for level in &mut over.levels {
        level.resets = Some(minutes(3)); // it was due
    }
    assert_eq!(falls(&over), []);
}

/// Two accounts, as the provider answers for them.
#[test]
fn an_account_that_used_a_reset_of_its_own_is_not_told_of_that() {
    let far = Some(FAR);
    let falls = |told: &mut Told| -> Vec<String> {
        let levels = [level(-5, 60.0, far), level(0, 0.0, far), level(5, 0.0, far)];
        let said = levels.iter().flat_map(|level| told.hears(&week(*level)));
        said.collect()
    };
    let mut told = Told::with(&[]);
    told.others = vec![elsewhere(true, &[(-5, 40.0), (0, 41.0), (5, 42.0)])];
    assert!(falls(&mut told).is_empty());
    told.others.clear(); // and it stays so
    assert!(told.hears(&week(level(10, 0.0, far))).is_empty());

    // Nobody else was asked yet. With time that says nothing.
    let mut told = Told::with(&[]);
    told.others = vec![elsewhere(true, &[(-5, 40.0)])];
    assert!(falls(&mut told).is_empty());
    assert!(told.hears(&week(level(15, 3.0, far))).is_empty());
    let said = told.hears(&week(level(20, 8.0, far)));
    assert_eq!(said.len(), 1);
    for word in ["Acme", "used", "early"] {
        assert!(!said[0].contains(word), "{said:?}");
    }

    let mut told = Told::with(&[]);
    told.others = vec![elsewhere(true, &[(-5, 40.0), (2, 0.0), (7, 0.0)])];
    assert!(falls(&mut told)[0].starts_with("Acme appears"));
}
