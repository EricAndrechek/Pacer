//! Whose the work of the ordinary login is, when somebody signs in to another account and
//! nobody can be asked about it. Work is never counted as somebody's who may not have done
//! it: unknown is right, wrong is not.

use pacer_domain::AccountLinks;
use pacer_ports::Views as _;

use super::*;

const THIRD: &str = "sk-ant-oat01-MARKER-initech";

/// When the refresh token of a sign-in ends, which no renewal changes.
pub fn sign_in_number(nth: i64) -> String {
    format!(r#","refreshTokenExpiresAt":{}"#, NOW + 30 * 24 * HOUR + nth)
}

impl World {
    /// Whose a request without a session of its own would be, so long after the beginning.
    fn whose(&self, after: i64) -> Option<String> {
        let links = AccountLinks::new(self.store.account_links().unwrap().value);
        let account = links.account_of(&request(UtcMs(NOW + after)))?;
        Some(account.as_str().trim_start_matches("anthropic/").to_owned())
    }

    fn each_hour(&self, hours: std::ops::Range<i64>) -> Vec<String> {
        self.each(HOUR, hours)
    }

    fn each(&self, of: i64, numbers: std::ops::Range<i64>) -> Vec<String> {
        let whose = numbers.map(|nth| self.whose(nth * of + of / 2));
        whose.map(Option::unwrap_or_default).collect()
    }
}

fn signed_in(token: &str, account: &str) -> World {
    let world = World::new();
    world.server.is_of(TOKEN, "acme");
    world.server.is_of(SECOND, "globex");
    world.server.is_of(THIRD, "initech");
    if account.is_empty() {
        world.server.refuses(token, 429);
    }
    world.sign_in(token, &sign_in_number(0));
    world
}

#[test]
fn what_was_done_while_limits_were_off_is_not_the_next_ones() {
    for starts_again in [false, true] {
        // An hour with the limits on, or none.
        for hours in [1, 0] {
            let mut world = signed_in(TOKEN, "acme");
            world.run(hours * HOUR);
            world.is_online = false;
            world.run(2 * HOUR);
            world.sign_in(SECOND, &sign_in_number(1));
            world.run(HOUR);
            if starts_again {
                world.restart();
            }
            // Nobody has looked, so nobody knows.
            let mut expected = ["acme", "", "", ""][1 - hours as usize..].to_vec();
            assert_eq!(world.each_hour(0..3 + hours), expected);
            world.is_online = true;
            world.run(HOUR);
            expected.truncate(hours as usize + 2);
            expected.extend(["globex", "globex"]);
            assert_eq!(world.each_hour(0..4 + hours), expected);
        }
    }
}

#[test]
fn who_stays_is_known_for_the_time_without_a_look_too() {
    let mut world = signed_in(TOKEN, "acme");
    world.run(HOUR);
    world.is_online = false;
    world.run(HOUR);
    // Claude Code renewed the login meanwhile.
    world.server.is_of("renewed", "acme");
    world.sign_in("renewed", &sign_in_number(0));
    world.run(HOUR);
    assert_eq!(world.each_hour(0..3), ["acme", "", ""]);
    world.is_online = true;
    world.run(HOUR);
    assert_eq!(world.each_hour(0..4), ["acme"; 4]);
}

#[test]
fn a_login_that_was_refused_leaves_its_work_to_nobody() {
    let mut world = signed_in(TOKEN, "");
    world.run(2 * HOUR);
    world.sign_in(SECOND, &sign_in_number(1));
    world.run(HOUR);
    assert_eq!(world.each_hour(0..3), ["", "", "globex"]);
}

#[test]
fn a_login_that_is_renewed_before_anybody_names_it_is_one() {
    let renewed = |ends: &dyn Fn(i64) -> String| {
        let mut world = World::new();
        for nth in 0..6 {
            world.sign_in(&format!("acme-{nth}"), &ends(nth));
            world.run(HOUR);
        }
        world.server.is_of("acme-5", "acme");
        world.run(HOUR);
        world.each_hour(0..7)
    };
    assert_eq!(renewed(&|_| sign_in_number(0)), ["acme"; 7]);
    // Nothing says that they are one.
    let unknown = ["", "", "", "", "", "acme", "acme"];
    assert_eq!(renewed(&|_| String::new()), unknown);
    assert_eq!(renewed(&sign_in_number), unknown);
    // One sign-in, and another plan.
    let plans = |nth| {
        format!(
            "{}{}",
            sign_in_number(0),
            [ULTRA, ""][usize::from(nth != 4)]
        )
    };
    assert_eq!(renewed(&plans), unknown);
}

#[test]
fn of_three_logins_only_the_one_that_was_asked_about_has_a_name() {
    // Before which steps the daemon starts again, and during which it does not run.
    for (restarts, stops) in (0..8).flat_map(|it| (0..8).map(move |stop| (it, stop))) {
        let mut world = signed_in(TOKEN, "");
        world.server.refuses(SECOND, 429);
        for (nth, token) in [TOKEN, SECOND, THIRD].into_iter().enumerate() {
            if restarts & (1 << nth) != 0 {
                world.restart();
            }
            if nth > 0 {
                world.sign_in(token, &sign_in_number(nth as i64));
            }
            if stops & (1 << nth) == 0 {
                world.run(10 * MINUTE);
            } else {
                world.clock.set(UtcMs(world.now().0 + 10 * MINUTE));
            }
        }
        world.run(10 * MINUTE);
        let expected = ["", "", "initech", "initech"];
        let whose = world.each(10 * MINUTE, 0..4);
        assert_eq!(whose, expected, "{restarts} {stops}");
    }
}

#[test]
fn somebody_who_was_there_before_is_not_there_again_without_a_word() {
    // Known, then refused, then another: the first one's work ends with the first one.
    for stops in [false, true] {
        let mut world = signed_in(TOKEN, "acme");
        world.run(HOUR);
        world.server.refuses(SECOND, 429);
        world.server.refuses(THIRD, 429);
        for (nth, token) in [(1, SECOND), (2, THIRD)] {
            world.sign_in(token, &sign_in_number(nth));
            if stops {
                world.clock.set(UtcMs(world.now().0 + HOUR));
                world.restart();
            } else {
                world.run(HOUR);
            }
        }
        world.run(HOUR);
        assert_eq!(world.each_hour(0..4), ["acme", "", "", ""], "{stops}");
        // And back to the first, whose token is known.
        world.sign_in(TOKEN, &sign_in_number(0));
        world.run(HOUR);
        assert_eq!(world.each_hour(0..5), ["acme", "", "", "", "acme"]);
    }
}

#[test]
fn who_signed_out_works_no_more() {
    let mut world = signed_in(TOKEN, "acme");
    world.run(HOUR);
    let file = world.home.path().join(".claude/.credentials.json");
    let text = fs::read_to_string(&file).unwrap();
    fs::remove_file(&file).unwrap();
    world.run(HOUR);
    world.put(".claude/.credentials.json", &text);
    world.run(HOUR);
    assert_eq!(world.each_hour(0..3), ["acme", "", "acme"]);
    // A file that is half written says nothing.
    world.put(".claude/.credentials.json", &text[..text.len() / 2]);
    world.round();
    world.put(".claude/.credentials.json", &text);
    world.run(HOUR);
    assert_eq!(world.each_hour(0..4), ["acme", "", "acme", "acme"]);
}

#[test]
fn who_is_there_until_the_clock_goes_back_is_not_there_for_ever() {
    // By a moment, as when the computer asked for the time.
    let mut world = signed_in(TOKEN, "acme");
    world.run(HOUR);
    world.clock.set(UtcMs(world.now().0 - MINUTE));
    world.is_online = false;
    world.run(HOUR);
    assert_eq!(world.each_hour(0..2), ["acme", ""]);

    // By a year that it was ahead. Right again, it looked once, and then limits went off.
    let mut world = signed_in(TOKEN, "acme");
    world.run(HOUR);
    let right = world.now();
    world.ahead = 400 * 24 * HOUR;
    world.clock.set(UtcMs(right.0 + world.ahead));
    world.round();
    (world.ahead, world.is_online) = (0, true);
    world.clock.set(UtcMs(right.0 + 10 * MINUTE));
    world.round();
    world.is_online = false;
    world.run(HOUR);
    assert_eq!(world.each(10 * MINUTE, 0..9)[..5], ["acme"; 5]);
    assert_eq!(world.each(10 * MINUTE, 7..12), [""; 5]);
}

#[test]
fn who_got_a_name_by_a_wrong_clock_has_an_end() {
    // Limits were off for a while, and on again by a clock that was ahead. It was right
    // again when the daemon stopped, and it was not yet time to ask anybody whether it was.
    let mut world = signed_in(TOKEN, "acme");
    world.run(10 * MINUTE);
    world.is_online = false;
    world.run(10 * MINUTE);
    (world.ahead, world.is_online) = (3 * HOUR, true);
    world.clock.set(UtcMs(world.now().0 + world.ahead));
    world.round();
    world.clock.set(UtcMs(world.now().0 - world.ahead));
    world.ahead = 0;
    world.run(MINUTE);
    // Then somebody else.
    world.clock.set(UtcMs(world.now().0 + 9 * MINUTE));
    world.server.refuses(SECOND, 429);
    world.sign_in(SECOND, &sign_in_number(1));
    world.restart();
    world.run(20 * MINUTE);
    assert_eq!(world.each(10 * MINUTE, 0..5), ["acme", "", "", "", ""]);
}
