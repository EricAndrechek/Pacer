//! An answer of the login that the machine had left just before: its request can have been on its
//! way while the login changed, so it does not say that the session stayed.

use super::*;

const SWITCHER: Evidence = Evidence::Switcher;
const BY_HAND: Evidence = Evidence::LoginFile;

/// The machine has been on Acme's login for long, and changed to each of `then` so many minutes
/// ago. The last answer of `s1` was of `last`.
fn changed(then: &[(i64, &str)], how: Evidence, last: (i64, &str)) -> World {
    heard(then, how, last, false, Evidence::Response)
}

/// The same, where that answer may be a refusal, and `s1` was known before by `known`.
fn heard(
    then: &[(i64, &str)],
    how: Evidence,
    (ago, whose): (i64, &str),
    refusing: bool,
    known: Evidence,
) -> World {
    let answer = LimitReading {
        refusing: Some(refusing),
        ..of(whose, day(ago, 99.0, "s1"))
    };
    let world = World::new([
        link(300, "acme", None),
        moved(240, "acme", Some("s1"), known),
        answer.into(),
        link(ago, whose, Some("s1")),
    ]);
    let then = then.iter();
    world.learn(then.map(|(ago, to)| moved(*ago, to, None, how.clone())));
    world
}

/// The login that it is judged by, and the others that it may still be on.
fn whose(session: &Session) -> (String, String) {
    let account = session.account.clone().unwrap();
    (account, session.may_still_bill.join(" "))
}

/// By when the answer came after the change, and by nothing that only another answer would tell.
#[test]
fn it_is_as_no_answer_since_the_change_for_a_quarter_of_an_hour_after_it() {
    // The change was so many minutes ago, and the answer.
    for (left, last, stayed) in [
        (10, 10, false),
        (10, 9, false),
        (20, 5, false),
        (20, 4, true),
        // However long ago all of it was.
        (200, 199, false),
        (200, 185, false),
        (200, 184, true),
    ] {
        let judged = |how| {
            let session = changed(&[(left, "globex")], how, (last, "acme")).session("s1");
            (whose(&session), session.since.is_some())
        };
        let pair = |one: &str, other: &str| (one.to_owned(), other.to_owned());
        let (by_switcher, by_hand) = match stayed {
            true => ((pair("acme", ""), false), (pair("acme", ""), false)),
            false => ((pair("globex", ""), true), (pair("globex", "acme"), true)),
        };
        assert_eq!(judged(SWITCHER), by_switcher, "{left} {last}");
        assert_eq!(judged(BY_HAND), by_hand, "{left} {last}");
    }
}

/// It is judged by the login that the machine is on now, if the one of its answer was left within
/// the quarter of an hour before that, whatever came in between.
#[test]
fn of_several_changes_the_last_login_counts() {
    let there_and_back = [(12, "globex"), (8, "acme")];
    let on = [(12, "globex"), (8, "initech")];
    let long_ago = [(30, "globex"), (8, "initech")];
    for (then, last, account, other) in [
        // Of the login that it is on again.
        (there_and_back, (10, "acme"), "acme", ""),
        (there_and_back, (7, "acme"), "acme", ""),
        (there_and_back, (10, "globex"), "acme", "globex"),
        (there_and_back, (7, "globex"), "acme", "globex"),
        (on, (7, "globex"), "initech", "globex"),
        (on, (7, "acme"), "initech", "acme"),
        (on, (13, "acme"), "initech", "acme"),
        // Acme's was left 23 minutes before this answer: it stayed there.
        (long_ago, (7, "acme"), "acme", ""),
        // And before this one it had not changed again, so nobody knows.
        (long_ago, (9, "acme"), "initech", "acme"),
    ] {
        let case = format!("{then:?} {last:?}");
        let by_hand = changed(&then, BY_HAND, last).session("s1");
        let expected = (account.to_owned(), other.to_owned());
        assert_eq!(whose(&by_hand), expected, "{case}");
        let by_switcher = changed(&then, SWITCHER, last).session("s1");
        let expected = (account.to_owned(), String::new());
        assert_eq!(whose(&by_switcher), expected, "{case}");
    }
}

/// A switcher says which login it went to, and not which it was on: before the first switch that
/// Pacer hears of, as on a new store, or after a time in which nobody knew, that was any that a
/// session was heard on.
#[test]
fn the_login_before_the_first_switch_is_any_that_a_session_was_heard_on() {
    let whose_of = |facts: Vec<Fact>| whose(&World::new(facts).session("s1")).0;
    // The switch was half an hour ago, and the last answer.
    for (last, account) in [
        (200, "globex"),
        (31, "globex"),
        (30, "globex"),
        (15, "globex"),
        (14, "acme"),
    ] {
        let first = |how| {
            vec![
                link(last, "acme", Some("s1")),
                moved(30, "globex", None, how),
            ]
        };
        assert_eq!(whose_of(first(SWITCHER)), account, "{last}");
        // A login file says who is there, and not that somebody else had been.
        assert_eq!(whose_of(first(BY_HAND)), "acme", "{last}");
        let mut again = first(BY_HAND);
        again.push(moved(29, "globex", None, SWITCHER));
        let account = if last == 14 { "globex" } else { account };
        assert_eq!(whose_of(again), account, "{last}");
        // Nobody knew for a while.
        let mut unheard = vec![link(900, "initech", None), moved(300, "", None, BY_HAND)];
        unheard.extend(first(SWITCHER));
        let expected = if last == 14 { "acme" } else { "globex" };
        assert_eq!(whose_of(unheard), expected, "{last}");
        // It was on another one, as everybody knew.
        let mut known = vec![link(900, "initech", None)];
        known.extend(first(SWITCHER));
        assert_eq!(whose_of(known), "acme", "{last}");
        let world = World::new(first(SWITCHER));
        let own = |asked: Asked| {
            let has_own = true;
            Asked { has_own, ..asked }.session("s1")
        };
        assert_eq!(whose(&world.ask(own).unwrap()).0, "acme", "{last}");
    }
}

/// Left alone, so that nothing of this is about them.
#[test]
fn a_login_of_its_own_and_a_machine_that_did_not_change_are_as_ever() {
    // A program that signs in by itself.
    let by_itself = Evidence::SessionRecord;
    let world = heard(&[(10, "globex")], SWITCHER, (9, "acme"), false, by_itself);
    let session = world.session("s1");
    assert_eq!(whose(&session), ("acme".into(), String::new()));
    assert_eq!(session.since, None);
    // One that says that it has a token of its own.
    let world = changed(&[(10, "globex")], SWITCHER, (9, "acme"));
    let own = |asked: Asked| {
        let has_own = true;
        Asked { has_own, ..asked }.session("s1")
    };
    let session = world.ask(own).unwrap();
    assert_eq!(whose(&session), ("acme".into(), String::new()));
    // A login that the machine never was on.
    let world = changed(&[(10, "globex")], SWITCHER, (9, "initech"));
    let session = world.session("s1");
    assert_eq!(whose(&session), ("initech".into(), String::new()));
    let world = changed(&[], SWITCHER, (9, "acme"));
    let session = world.session("s1");
    assert_eq!(whose(&session), ("acme".into(), String::new()));
    assert_eq!(session.since, Some(UtcMs(NOON - 300 * MINUTE)));
}

/// The login that it had refused it after the switch: it may still use that one. It is to try
/// again twice as long after the change, so that it waits, and never for the reset.
#[test]
fn one_that_was_refused_waits_as_long_again_as_the_change_was_ago() {
    // The change was so many minutes ago, the refusal, and whether it waits on.
    for (left, last, waits) in [
        (10, 10, false),
        (1, 1, false),
        (0, 0, true),
        (10, 4, true),
        (10, 5, false),
        (17, 7, true),
        (200, 190, false),
    ] {
        let then = [(left, "globex")];
        let world = heard(&then, SWITCHER, (last, "acme"), true, Evidence::Response);
        let session = world.session("s1");
        let other = if waits { "acme" } else { "" };
        let expected = ("globex".to_owned(), other.to_owned());
        assert_eq!(whose(&session), expected, "{left} {last}");
        let refused = waits.then_some(UtcMs(NOON - last * MINUTE));
        assert_eq!(session.refused, refused, "{left} {last}");
    }
}
