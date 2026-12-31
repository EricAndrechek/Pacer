//! A clock that was wrong for a while, as on a computer that has none of its own and asks
//! for the time only after it has started.

use super::*;

const DAY: i64 = 24 * HOUR;

/// Somebody works with a login that is good by any clock here.
fn signed_in() -> World {
    let world = World::new();
    let until = (NOW + 100 * DAY).to_string();
    let text = login(TOKEN, "").replace("1797600000000", &until);
    world.put(".claude/.credentials.json", &text);
    world
}

/// One question with a clock that is so far ahead, and then a few hours by the right one:
/// how many seconds after it was right somebody was asked.
fn after_a_clock(ahead: i64, starts_again: bool, set: &dyn Fn(&World)) -> Vec<i64> {
    let mut world = signed_in();
    set(&world);
    world.clock.set(UtcMs(NOW + ahead));
    world.round();
    assert_eq!(world.server.asked().len(), 1);
    world.server.is_of(TOKEN, "acme");
    world.clock.set(UtcMs(NOW + 10 * SECOND_MS));
    if starts_again {
        world.restart();
    }
    world.times(HOUR)
}

#[test]
fn one_question_by_a_clock_that_was_ahead_is_not_the_last() {
    for ahead in [MINUTE, DAY, 30 * DAY] {
        for starts_again in [false, true] {
            let after = |set: &dyn Fn(&World)| after_a_clock(ahead, starts_again, set);
            let every_five_minutes: Vec<_> = (1..12).map(|nth| nth * 300).collect();
            let answered = after(&|world| world.server.is_of(TOKEN, "acme"));
            assert_eq!(answered, every_five_minutes, "{ahead}");
            // As long as after one refusal, which is as long.
            let refused = after(&|world| world.server.refuses(TOKEN, 429));
            assert_eq!(refused, every_five_minutes, "{ahead}");
        }
    }
}

#[test]
fn a_clock_that_jumps_while_the_server_is_asked_makes_no_rule_longer() {
    // Asked by the right clock, and refused by one that was a month ahead by then.
    let mut world = signed_in();
    world.server.refuses(TOKEN, 429);
    world.round();
    let token = world.asking.kept.tokens.values_mut().next().unwrap();
    token.cooling = Some(UtcMs(NOW + 30 * DAY));
    world.server.is_of(TOKEN, "acme");
    assert_eq!(world.server.asked().len(), 1);
    assert_eq!(world.times(HOUR).first(), Some(&300));
}

#[test]
fn what_a_switcher_did_by_a_wrong_clock_stops_nobody() {
    for starts_again in [false, true] {
        let mut world = signed_in();
        world.server.is_of(TOKEN, "acme");
        world.put(".local/share/claude-swap/sequence.json", ROSTER_TEXT);
        // A day ahead it asked, was answered, and wants to ask again in ten minutes. Then
        // it was turned off.
        let at = (NOW + DAY) / 1000;
        let row = format!(
            r#"{{"schemaVersion":2,"accounts":{{"1":{{"organizationUuid":"acme","fetchedAt":{at}.0,
            "lastAttemptAt":{at}.0,"nextPollAt":{}.0,"lastGood":{{"five_hour":{{"pct":7.0}}}}}}}}}}"#,
            at + 600
        );
        world.put(".local/share/claude-swap/cache/usage.json", &row);
        world.round();
        assert_eq!(world.server.asked().len(), 0);
        if starts_again {
            world.restart();
        }
        let asked = world.times(HOUR);
        assert!(asked[0] <= 20 * 60, "{asked:?}");
        assert!(asked.len() >= 8, "{asked:?}");
    }
}

/// What it says by the right clock is news, whatever it said by a wrong one.
#[test]
fn what_a_switcher_hears_by_the_right_clock_is_taken() {
    let mut world = signed_in();
    world.is_online = false;
    world.put(".local/share/claude-swap/sequence.json", ROSTER_TEXT);
    let hear = |world: &mut World, percent: i64| {
        let at = world.now().0 / 1000;
        let row = format!(
            r#"{{"schemaVersion":2,"accounts":{{"1":{{"organizationUuid":"acme","fetchedAt":{at}.0,
            "lastAttemptAt":{at}.0,"nextPollAt":{at}.0,
            "lastGood":{{"five_hour":{{"pct":{percent}.0}}}}}}}}}}"#
        );
        world.put(".local/share/claude-swap/cache/usage.json", &row);
        accounts_read(&world.round()).len()
    };
    world.clock.set(UtcMs(NOW + DAY));
    assert_eq!(hear(&mut world, 7), 1);
    world.clock.set(UtcMs(NOW));
    world.round();
    world.clock.set(UtcMs(NOW + 10 * MINUTE));
    assert_eq!(hear(&mut world, 8), 1);
}

/// What a switcher got an answer with is said of the token, so that nobody reads Pacer's own
/// silence as the token being unused.
#[test]
fn a_token_says_when_a_switcher_last_got_an_answer_with_it() {
    let mut world = signed_in();
    world.server.is_of(TOKEN, "acme");
    world.put(".local/share/claude-swap/sequence.json", ROSTER_TEXT);
    let at = world.now().0 / 1000 - 120;
    let row = format!(
        r#"{{"schemaVersion":2,"accounts":{{"1":{{"organizationUuid":"acme","fetchedAt":{at}.0,
        "lastAttemptAt":{at}.0,"nextPollAt":{}.0,"lastGood":{{"five_hour":{{"pct":7.0}}}}}}}}}}"#,
        at + 600
    );
    world.put(".local/share/claude-swap/cache/usage.json", &row);
    world.round();
    let rows = world.asking.tokens(world.now());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].last, None);
    assert_eq!(rows[0].switcher_answered, Some(UtcMs(at * 1000)));
}
