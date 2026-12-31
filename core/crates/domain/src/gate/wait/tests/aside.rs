//! A wait for spare capacity on another login, with the pause of a limit beneath it or none
//! (H4): the looks of a hold end nothing, and the first look after it judges the limit as the
//! wait would have all along.

use super::*;

/// The short and the long limit of `account` at `at`, which reset at so many seconds from the
/// start.
fn windows(account: &str, at: i64, (short, short_ends): (f64, i64), week: f64) -> Vec<Window> {
    let of = |id: &str, percent: f64, ends: i64| Window {
        account: account.to_owned(),
        half_hour: Some(0.0),
        ..window(id, percent, Some(ends - at))
    };
    vec![of("5h", short, short_ends), of("7d", week, 500_000)]
}

fn seen<'a>(at: i64, windows: &'a [Window], login_ahead: Option<&'a str>) -> Look<'a> {
    Look {
        now: after(at),
        windows,
        binding: windows,
        runs: None,
        others: &[],
        follows_login: true,
        heartbeat: None,
        login_ahead,
    }
}

const ENDS: i64 = 15_000;

fn held(wait: &Wait) -> Option<(&str, &str)> {
    let held = wait.held()?;
    Some((held.stop.account.as_str(), held.stop.id.as_str()))
}

/// With room, and nothing before it: nothing to hold to, and the first look after is room.
#[test]
fn a_hold_with_room_beneath_it_leaves_nothing_behind() {
    for armed in [false, true] {
        let mut wait = Wait::new(WaitRules { armed, ..RULES }, None);
        for at in (0..200_000).step_by(900) {
            let room = windows("acme", at, (40.0, 300_000), 30.0);
            assert_eq!(wait.aside(&seen(at, &room, None)), None);
        }
        let room = windows("acme", 200_000, (40.0, 300_000), 30.0);
        let step = wait.look(&seen(200_000, &room, None));
        // An armed one has had the pause that it was armed for.
        assert_eq!(step.end, Some(End::Room), "{armed}");
    }
}

/// The limit rises because everyone stopped: once there is spare, the pause stands where it
/// began (T2), and it ends with its reset.
#[test]
fn a_limit_that_rose_during_a_hold_is_no_room_after_it() {
    let at_limit = |cap: f64| WaitRules {
        bar: Bar {
            cap: Some(cap),
            margin: 0,
        },
        ..RULES
    };
    let mut wait = Wait::new(at_limit(95.0), None);
    let full = |at: i64| windows("acme", at, (96.0, ENDS), 30.0);
    assert!(wait.look(&seen(0, &full(0), None)).record.is_some());
    // What counts as full from now on.
    wait.rules = at_limit(99.0);
    let beneath = wait.aside(&seen(600, &full(600), None)).unwrap();
    assert_eq!(beneath.stop.limit, 95.0);
    let step = wait.look(&seen(1_200, &full(1_200), None));
    assert_eq!(step.end, None);
    let says = |say: &Say| matches!(say, Say::Waiting { .. });
    assert!(step.says.iter().any(says), "says again what it waits for");
    let empty = windows("acme", ENDS, (0.0, ENDS + 18_000), 30.0);
    let step = wait.look(&seen(ENDS, &empty, None));
    assert!(matches!(
        step.end,
        Some(End::Resumed(Resumed::Reset { .. }))
    ));
}

/// Its reset comes during the hold: then there is nothing beneath any more.
#[test]
fn a_reset_during_a_hold_ends_the_pause_beneath_it() {
    let mut wait = Wait::new(RULES, None);
    wait.look(&seen(0, &windows("acme", 0, (99.0, ENDS), 30.0), None));
    let full = windows("acme", 600, (99.0, ENDS), 30.0);
    assert!(wait.aside(&seen(600, &full, None)).is_some());
    let empty = windows("acme", ENDS, (0.0, ENDS + 18_000), 30.0);
    assert_eq!(wait.aside(&seen(ENDS, &empty, None)), None);
    // Nor through a switch: its time came, wherever the machine is.
    let mut wait = Wait::new(RULES, None);
    wait.look(&seen(0, &windows("acme", 0, (99.0, ENDS), 30.0), None));
    let other = |at| windows("globex", at, (10.0, 300_000), 30.0);
    assert!(wait.aside(&seen(600, &other(600), None)).is_some());
    assert_eq!(wait.aside(&seen(ENDS, &other(ENDS), None)), None);
}

/// The login fills, the switcher has no spare and moves the machine, and later there is some:
/// the pause of the login that was left is held through all of it and ends as a switch does.
#[test]
fn a_switch_during_a_hold_is_judged_once_there_is_spare() {
    let left = |percent: f64| {
        let mut wait = Wait::new(RULES, None);
        wait.look(&seen(0, &windows("acme", 0, (99.0, ENDS), 30.0), None));
        let old = windows("acme", 60, (99.0, ENDS), 30.0);
        let beneath = wait.aside(&seen(60, &old, None)).unwrap();
        assert_eq!(beneath.stop.account, "acme");
        // The limits do not follow at once (A3).
        assert!(wait.aside(&seen(120, &old, Some("globex"))).is_some());
        let new = |at| windows("globex", at, (percent, 18_000), 30.0);
        for at in (180..9_000).step_by(900) {
            wait.aside(&seen(at, &new(at), None));
        }
        let mut last = wait.clone();
        (last.look(&seen(9_000, &new(9_000), None)), wait)
    };
    let (step, wait) = left(20.0);
    assert_eq!(held(&wait), Some(("acme", "5h")));
    let switched = Resumed::Switched {
        from: "acme".to_owned(),
        to: "globex".to_owned(),
    };
    assert_eq!(step.end, Some(End::Resumed(switched)));
    // Full as well: then that is the pause, and no word of spare capacity ends it.
    let (step, wait) = left(99.0);
    assert_eq!(held(&wait), Some(("globex", "5h")));
    assert_eq!(step.end, None);
    assert_eq!(step.record.unwrap().stop.account, "globex");
}

/// A pause that begins during the hold is held to as one that was there before.
#[test]
fn a_login_that_fills_during_a_hold_is_a_pause_after_it() {
    let mut wait = Wait::new(RULES, None);
    let at = |at: i64, percent: f64| windows("acme", at, (percent, ENDS), 30.0);
    assert_eq!(wait.aside(&seen(0, &at(0, 50.0), None)), None);
    assert!(wait.aside(&seen(60, &at(60, 99.0), None)).is_some());
    let step = wait.look(&seen(120, &at(120, 99.0), None));
    assert_eq!(step.end, None);
    assert!(step.record.is_some());
}

/// However long it takes, a hold uses up none of the time that a wait gives a limit: neither
/// `--max-wait` of a limit that says no reset, nor the time for limits that cannot be read.
#[test]
fn a_hold_uses_up_no_time_of_a_wait() {
    let mut wait = Wait::new(RULES, None);
    let undated = |_: i64| {
        let mut windows = windows("acme", 0, (99.0, ENDS), 30.0);
        windows[0].resets_in = None;
        windows
    };
    wait.look(&seen(0, &undated(0), None));
    for at in (60..700_000).step_by(3_600) {
        assert!(wait.aside(&seen(at, &undated(at), None)).is_some());
    }
    let step = wait.look(&seen(700_000, &undated(700_000), None));
    assert_eq!(step.end, None);
    let step = wait.look(&seen(700_000 + RULES.max_wait + 60, &undated(0), None));
    assert!(matches!(step.end, Some(End::TooFar(_))));

    let mut wait = Wait::new(RULES, None);
    let room = windows("acme", 0, (40.0, 90_000), 30.0);
    wait.aside(&seen(0, &room, None));
    assert_eq!(wait.unread(after(60), Unread::Empty).end, None);
}
