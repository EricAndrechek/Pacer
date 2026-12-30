//! Which window a refusal is of, and for how long it stands.

use super::*;

/// An answer that says that the server refused, and neither how much is used nor until when.
fn refused(ago: i64, window: &LimitReading) -> LimitReading {
    LimitReading {
        at: UtcMs(NOON - ago * MINUTE),
        amount: Amount::default(),
        resets: None,
        refusing: Some(true),
        ..window.clone()
    }
}

/// The same, of one that does say until when.
fn refused_until(ago: i64, window: &LimitReading) -> LimitReading {
    LimitReading {
        resets: window.resets,
        ..refused(ago, window)
    }
}

/// An answer to a request that went through, which says no more than that.
fn let_through(ago: i64, window: &LimitReading) -> LimitReading {
    LimitReading {
        refusing: Some(false),
        ..refused(ago, window)
    }
}

/// As whoever is asked for all limits lists it.
fn asked(ago: i64, percent: f64, window: &LimitReading) -> LimitReading {
    LimitReading {
        at: UtcMs(NOON - ago * MINUTE),
        session: None,
        source: SourceId::new("usage-endpoint"),
        amount: Amount::share(percent / 100.0),
        refusing: None,
        ..window.clone()
    }
}

/// The same, of one that nobody has used yet: it has not begun.
fn unused(ago: i64, window: &LimitReading) -> LimitReading {
    LimitReading {
        resets: None,
        ..asked(ago, 0.0, window)
    }
}

/// `window` as it ends `minutes` after noon.
fn until(minutes: i64, window: &LimitReading) -> LimitReading {
    LimitReading {
        resets: Some(UtcMs(NOON + minutes * MINUTE)),
        ..window.clone()
    }
}

/// How the only window there is stands: its level, whether it is refused, and in how many minutes
/// it resets, if anybody knows. A window that is due is none.
fn now(readings: &[&LimitReading]) -> Option<(f64, bool, Option<i64>)> {
    let facts = readings.iter().map(|it| Fact::from((*it).clone()));
    let mut windows = World::new(facts).limits().windows;
    assert_eq!(windows.len(), 1, "{windows:?}");
    let window = windows.remove(0);
    let minutes = window.resets_in.map(|left| left / 60);
    (!window.is_due()).then_some((window.percent, window.refusing, minutes))
}

/// The two windows of an account, of 5 hours and of a week, and how long each is in minutes.
fn windows() -> [(LimitReading, i64); 2] {
    [
        (day(60, 72.0, "s1"), 5 * 60),
        (week(60, 72.0, "s1"), 7 * 24 * 60),
    ]
    .map(|(window, length)| (of("acme", window), length))
}

/// #899: the level of the window that had ended hid it, and the gate said go while the server
/// refused.
#[test]
fn one_that_comes_after_a_reset_is_of_the_next_window() {
    for (window, length) in windows() {
        let old = until(-20, &window);
        assert_eq!(now(&[&old]), None);
        // It stands by itself, for a quarter of an hour: nothing of the old window is in it.
        assert_eq!(
            now(&[&old, &refused(14, &window)]),
            Some((100.0, true, None))
        );
        assert_eq!(now(&[&old, &refused(16, &window)]), None);
        // Or until the time that it says.
        let next = until(length - 20, &window);
        let stands = Some((100.0, true, Some(length - 20)));
        assert_eq!(now(&[&old, &refused_until(19, &next)]), stands);
        // One of the window that ended is over with it, whether it said so or not.
        let old = until(-2, &window);
        assert_eq!(now(&[&old, &refused(3, &window)]), None);
        assert_eq!(now(&[&old, &refused_until(3, &old)]), None);
        // At the reset is after it.
        assert_eq!(
            now(&[&old, &refused(2, &window)]),
            Some((100.0, true, None))
        );
    }
}

/// What lifts it: a request that goes through. Whoever lists the limits has no word on refusals.
#[test]
fn it_stands_until_a_request_goes_through() {
    for (window, length) in windows() {
        let old = until(-9, &window);
        let refusal = refused(5, &window);
        assert_eq!(now(&[&old, &refusal, &let_through(4, &window)]), None);
        let answer = let_through(6, &window);
        let stands = Some((100.0, true, None));
        assert_eq!(now(&[&old, &answer, &refusal]), stands);

        let next = until(length - 9, &window);
        let went_through = LimitReading {
            at: UtcMs(NOON - 4 * MINUTE),
            ..next.clone()
        };
        let left = Some(length - 9);
        assert_eq!(
            now(&[&old, &refusal, &went_through]),
            Some((72.0, false, left))
        );
        // A list has its level, and the refusal stands on it: of the window that is open, or of
        // one that nobody had used by then.
        for ago in [4, 6] {
            let listed = asked(ago, 1.0, &next);
            assert_eq!(now(&[&old, &refusal, &listed]), Some((1.0, true, left)));
            let listed = unused(ago, &window);
            assert_eq!(now(&[&old, &refusal, &listed]), Some((0.0, true, None)));
        }
        // It read what stood before the reset.
        assert_eq!(now(&[&old, &refusal, &asked(4, 72.0, &old)]), stands);
    }
}

/// A refusal is over with its window, however that ended: everybody would be held on it while the
/// server answers.
#[test]
fn it_does_not_outlive_its_window() {
    for (window, length) in windows() {
        // Read a minute before the reset, and the next window is there.
        let full = LimitReading {
            amount: Amount::share(0.99),
            ..until(-2, &window)
        };
        let next = asked(1, 0.0, &until(length - 2, &window));
        let refusal = refused(3, &window);
        assert_eq!(
            now(&[&full, &refusal, &next]),
            Some((0.0, false, Some(length - 2)))
        );
        // Given back early, in the first half of the window or the second.
        for left in [length / 4, length * 3 / 4] {
            let full = until(left, &full);
            for refusal in [refused(3, &window), refused_until(3, &full)] {
                let given_back = asked(1, 0.0, &until(length - 2, &window));
                let free = Some((0.0, false, Some(length - 2)));
                assert_eq!(now(&[&full, &refusal, &given_back]), free);
                let free = Some((0.0, false, None));
                assert_eq!(now(&[&full, &refusal, &unused(1, &window)]), free);
            }
            // And refused again after that.
            let again = refused_until(0, &until(length - 2, &window));
            let stands = Some((100.0, true, Some(length - 2)));
            assert_eq!(now(&[&full, &again]), stands);
        }
    }
}
