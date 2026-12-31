use super::*;

const WEEK_MS: i64 = 7 * DAY_MS;
const HOURS_MS: i64 = 5 * 60 * MINUTE_MS;
/// Three days after the minutes that the readings are at.
const FAR: UtcMs = UtcMs(3 * DAY_MS);

/// `(minute, percent, when it resets)`, heard in that order.
fn heard(length_ms: i64, levels: &[(i64, f64, Option<UtcMs>)]) -> Option<i64> {
    let mut falls = Falls::default();
    for (minute, percent, resets) in levels {
        let level = Reading {
            at: UtcMs(minute * MINUTE_MS),
            percent: *percent,
            resets: *resets,
        };
        falls.hear(level, length_ms);
    }
    falls.reset_early_at().map(|at| at.0 / MINUTE_MS)
}

#[test]
fn a_fall_that_stays_low_is_a_reset_from_when_it_was_first_low() {
    let far = Some(FAR);
    // Read low at 5, and still at 9: four minutes, and it is sure.
    let levels = [(0, 60.0, far), (5, 0.0, far), (7, 1.0, far), (9, 2.0, far)];
    assert_eq!(heard(WEEK_MS, &levels), Some(5));
    // At 8 it was low for three minutes only.
    assert_eq!(heard(WEEK_MS, &levels[..3]), None);
    // Once it is sure, what comes later in the window changes nothing.
    let later = [
        (0, 60.0, far),
        (5, 0.0, far),
        (9, 2.0, far),
        (300, 40.0, far),
    ];
    assert_eq!(heard(WEEK_MS, &later), Some(5));
    // The moment of the reset differs a little each time, and a window without one is low.
    let off = |seconds: i64| Some(UtcMs(FAR.0 + seconds * 1000));
    let levels = [(0, 60.0, far), (5, 0.0, off(3)), (10, 0.0, None)];
    assert_eq!(heard(WEEK_MS, &levels), Some(5));
    // The level before can be from hours ago.
    let levels = [(-200, 60.0, far), (5, 0.0, far), (10, 0.0, far)];
    assert_eq!(heard(WEEK_MS, &levels), Some(5));
}

#[test]
fn what_is_no_reset_before_its_time() {
    let (far, next) = (Some(FAR), Some(UtcMs(FAR.0 + WEEK_MS)));
    let soon = Some(UtcMs(20 * MINUTE_MS));
    for (what, length, levels) in [
        (
            "it was reset when it was due",
            WEEK_MS,
            vec![(0, 60.0, far), (5, 0.0, next), (10, 0.0, next)],
        ),
        (
            "it had less than half an hour to go",
            WEEK_MS,
            vec![(0, 60.0, soon), (5, 0.0, soon), (10, 0.0, soon)],
        ),
        (
            "it was one wrong answer",
            WEEK_MS,
            vec![
                (0, 60.0, far),
                (5, 0.0, far),
                (6, 58.0, far),
                (11, 0.0, far),
            ],
        ),
        (
            "it was not much of a week",
            WEEK_MS,
            vec![(0, 14.0, far), (5, 0.0, far), (10, 0.0, far)],
        ),
        (
            "it was not much of a short window",
            HOURS_MS,
            vec![(0, 24.0, far), (5, 0.0, far), (10, 0.0, far)],
        ),
        (
            "it did not fall far enough",
            WEEK_MS,
            vec![(0, 60.0, far), (5, 6.0, far), (10, 6.0, far)],
        ),
        (
            // 2026-12-24: half of a week was given back. The limit is believed at once, and
            // the burn goes on across the step: it is no new window.
            "only some of it was given back",
            WEEK_MS,
            vec![
                (0, 98.0, far),
                (3, 50.0, far),
                (6, 51.0, far),
                (20, 52.0, far),
            ],
        ),
        (
            "a reading from before came late",
            WEEK_MS,
            vec![(0, 60.0, far), (5, 0.0, far), (3, 0.0, far)],
        ),
    ] {
        assert_eq!(heard(length, &levels), None, "{what}");
    }
    // A short window that was a quarter full is as much.
    let hours = [(0, 25.0, far), (5, 0.0, far), (10, 0.0, far)];
    assert_eq!(heard(HOURS_MS, &hours), Some(5));
}

#[test]
fn a_new_window_has_no_fall_of_the_last() {
    let (far, next) = (Some(FAR), Some(UtcMs(FAR.0 + WEEK_MS)));
    let levels = [
        (0, 60.0, far),
        (5, 0.0, far),
        (10, 0.0, far),
        (FAR.0 / MINUTE_MS + 1, 1.0, next),
    ];
    assert_eq!(heard(WEEK_MS, &levels), None);
    // Nor when it has no end yet, once the old one is over.
    let levels = [(0, 60.0, far), (5, 0.0, far), (10, 0.0, far)];
    let mut over = levels.to_vec();
    over.push((FAR.0 / MINUTE_MS, 0.0, None));
    assert_eq!(heard(WEEK_MS, &over), None);
}

#[test]
fn the_alerts_remember_a_fall_as_they_always_wrote_it() {
    let fell = Fell {
        from: 60.0,
        to: 1.0,
        at: UtcMs(5),
        resets: UtcMs(9),
        is_cleared: false,
        is: Is::Sure,
    };
    let written = serde_json::to_value(&fell).unwrap();
    let as_before = serde_json::json!({
        "from": 60.0, "to": 1.0, "at": 5, "resets": 9, "is_cleared": false, "is": "sure"
    });
    assert_eq!(written, as_before);
    assert_eq!(serde_json::from_value::<Fell>(as_before).unwrap(), fell);
}
