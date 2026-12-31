//! The gate where the login of the computer changes while a request is on its way: its answer comes
//! after the change and is of the login before. It says nothing of where the next one goes, and a
//! session that is paused makes none that could tell.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use common::limits::{HOUR, MINUTE, NINE, World, beat, beat_of, said, sign_in};
use pacer_domain::Evidence;
use serde_json::{Value, json};

const GATE: &str = "gate --model opus";
const HOLD: &str = "gate --model opus --hold";
const SECOND: i64 = 1_000;
/// When Acme's limit resets.
const RESET: i64 = NINE + 4 * HOUR;

fn refused() -> Value {
    json!({"unified-status": "rejected", "unified-5h-status": "rejected"})
}

/// `s1` works on Acme's login, which is full, and Globex's has room.
fn full() -> World {
    full_and(true)
}

/// The same, where Pacer may not know that Acme's is the computer's.
fn full_and(is_known: bool) -> World {
    let mut world = World::new();
    world.answer("s9", "globex", 5, NINE + 5 * HOUR, &json!({}));
    world.answer("s1", "acme", 99, RESET, &json!({}));
    if is_known {
        sign_in(&world, "acme", Evidence::Switcher);
    }
    world.pass(MINUTE);
    assert_eq!(world.run(GATE, "s1").0, Some(10));
    world
}

/// The computer goes to Globex's login, and `more` of Acme's comes 5 s after that.
fn switch(world: &mut World, how: Evidence, more: &Value) {
    sign_in(world, "globex", how);
    // The clock moves last: a wait that sleeps looks as soon as it does, and has to find both.
    world.now += 5 * SECOND;
    world.answer("s1", "acme", 99, RESET, more);
    world.pass(0);
}

/// What each way to ask says now.
fn asked(world: &World) -> [Option<i32>; 2] {
    [HOLD, GATE].map(|line| world.run(line, "s1").0)
}

/// How long a wait that began before `then` goes on after it, in steps of `step`: up to `most`.
fn wait_over(world: &mut World, step: i64, most: i64, then: impl FnOnce(&mut World)) -> i64 {
    let mut wait = world.start("wait", "s1");
    assert!(world.asleep(&mut wait), "{:?}", said(wait));
    then(world);
    let from = world.now;
    world.pass(step);
    while world.asleep(&mut wait) {
        let is_late = world.now - from > most;
        if is_late {
            wait.kill().unwrap();
        }
        assert!(!is_late, "it waits on after {most} ms");
        world.pass(step);
    }
    let (exit, out) = said(wait);
    assert!(exit == Some(0) && out.ends_with("Resume.\n"), "{out}");
    world.now - from
}

/// It asks nothing while it is paused, and need not: by a switcher, whether that says that it
/// runs or not.
#[test]
fn an_answer_that_was_on_its_way_pauses_nobody() {
    for beats in [false, true] {
        let mut world = full();
        if beats {
            beat(&world, "globex", false);
        }
        switch(&mut world, Evidence::Switcher, &json!({}));
        assert_eq!(asked(&world), [Some(0); 2], "{beats}");
        // Nor later, with nothing more heard of it.
        world.pass(HOUR);
        if beats {
            beat(&world, "globex", false);
        }
        assert_eq!(asked(&world), [Some(0); 2], "{beats}");

        let mut world = full();
        let took = wait_over(&mut world, 15 * SECOND, 2 * MINUTE, |world| {
            if beats {
                beat(world, "globex", false);
            }
            switch(world, Evidence::Switcher, &json!({}));
        });
        assert!(took <= MINUTE, "{took}");
    }
}

/// A switcher's log names the login that it went to. Where that is the first that Pacer hears of,
/// as on a new store with a login that it may not read, the one before has no name.
#[test]
fn the_first_switch_that_is_heard_of_pauses_nobody() {
    for more in [None, Some(json!({}))] {
        let mut world = full_and(false);
        let took = wait_over(&mut world, 15 * SECOND, 2 * MINUTE, |world| match &more {
            Some(more) => switch(world, Evidence::Switcher, more),
            None => sign_in(world, "globex", Evidence::Switcher),
        });
        assert!(took <= 2 * MINUTE, "{took}");
        assert_eq!(asked(&world), [Some(0); 2]);
        // It has one of its own after all, and says so later.
        world.pass(15 * MINUTE);
        world.answer("s2", "acme", 99, RESET, &json!({}));
        world.answer("s1", "acme", 99, RESET, &json!({}));
        assert_eq!(asked(&world), [Some(10); 2]);
    }
}

/// One that is known to have stayed is still known to at the next switch, as soon as it answers:
/// that its account is the same as before says so once more. Another session of that login tells of
/// the same limits before and after it, so they are no news of this one's.
#[test]
fn one_that_stayed_is_held_after_the_next_switch_too() {
    let mut world = full();
    world.answer("s8", "initech", 5, NINE + 5 * HOUR, &json!({}));
    let both = |world: &mut World| {
        for session in ["s2", "s1", "s2"] {
            world.answer(session, "acme", 99, RESET, &json!({}));
            world.pass(SECOND);
        }
    };
    sign_in(&world, "globex", Evidence::Switcher);
    world.pass(16 * MINUTE);
    both(&mut world);
    assert_eq!(asked(&world), [Some(10); 2]);
    for to in ["initech", "globex", "initech"] {
        world.pass(20 * MINUTE);
        sign_in(&world, to, Evidence::Switcher);
        world.pass(MINUTE);
        both(&mut world);
        for pass in [0, MINUTE, 5 * MINUTE] {
            world.pass(pass);
            assert_eq!(asked(&world), [Some(10); 2], "{to} {pass}");
        }
    }
}

/// W2: a session that says that it has a login of its own goes with no switch, before its next
/// answer as after it. Without the word it is as any other.
#[test]
fn one_with_a_login_of_its_own_is_held_through_a_switch() {
    for how in [Evidence::Switcher, Evidence::LoginFile] {
        let mut world = full();
        world.env.insert("PACE_OWN_LOGIN", "1".into());
        assert_eq!(asked(&world), [Some(10); 2]);
        sign_in(&world, "globex", how.clone());
        for pass in [SECOND, 5 * MINUTE, HOUR] {
            world.pass(pass);
            assert_eq!(asked(&world), [Some(10); 2], "{how:?} {pass}");
            let (_, out) = world.run(GATE, "s1");
            assert!(!out.contains("may still be on"), "{out}");
        }
        world.env.remove("PACE_OWN_LOGIN");
        let expected = if how == Evidence::Switcher { 0 } else { 10 };
        assert_eq!(asked(&world), [Some(expected); 2], "{how:?}");
    }
}

/// A switch as a daemon hears of it that sees the login file first: somebody else is signed in, a
/// moment later it is Globex, and then the switcher says so.
fn switch_in_steps(world: &mut World, mut then: impl FnMut(&mut World)) {
    for (account, how) in [
        ("", Evidence::LoginFile),
        ("globex", Evidence::LoginFile),
        ("globex", Evidence::Switcher),
    ] {
        sign_in(world, account, how);
        world.pass(SECOND);
        then(world);
        world.pass(SECOND);
    }
}

/// In between nobody knows the login for some seconds. That is no time in which it can have been
/// any: a session on a login that the computer never was on stays there, and says nothing of it.
#[test]
fn a_moment_without_a_name_moves_no_session_of_another_login() {
    for (its, others, exit) in [(99, 5, 10), (20, 99, 0)] {
        for step in 0..=3 {
            let mut world = World::new();
            world.answer("s9", "globex", others, RESET, &json!({}));
            sign_in(&world, "acme", Evidence::Switcher);
            world.pass(HOUR);
            // Its last answer comes before the switch, or after one of its steps.
            let mut nth = 0;
            let mut answers = |world: &mut World| {
                if nth == step {
                    world.answer("s1", "initech", its, RESET, &json!({}));
                }
                nth += 1;
            };
            answers(&mut world);
            world.pass(SECOND);
            switch_in_steps(&mut world, answers);
            for pass in [0, MINUTE, 10 * MINUTE, 20 * MINUTE] {
                world.pass(pass);
                let case = format!("{its}% {step} {pass}");
                assert_eq!(asked(&world), [Some(exit); 2], "{case}");
            }
        }
    }
}

/// W2: nobody knows whether a session follows, so both logins are judged, as of one that had no
/// answer since. Its wait ends at the reset of the one before.
#[test]
fn after_a_switch_by_hand_it_is_judged_on_both() {
    for beats in [false, true] {
        let mut world = full();
        if beats {
            beat(&world, "globex", false);
        }
        switch(&mut world, Evidence::LoginFile, &json!({}));
        assert_eq!(asked(&world), [Some(10); 2], "{beats}");
        let (_, out) = world.run(GATE, "s1");
        assert!(out.contains("it may still be on acme"), "{out}");
        let left = RESET - world.now;
        let took = wait_over(&mut world, 5 * MINUTE, 5 * HOUR, |_| {});
        assert!((left..left + 15 * MINUTE).contains(&took), "{took}");
    }
    // The switcher says so a moment after the login file showed it: then all of them moved.
    let mut world = full();
    switch(&mut world, Evidence::LoginFile, &json!({}));
    assert_eq!(asked(&world), [Some(10); 2]);
    let took = wait_over(&mut world, 15 * SECOND, 2 * MINUTE, |world| {
        sign_in(world, "globex", Evidence::Switcher);
    });
    assert!(took <= MINUTE, "{took}");
}

/// An answer of a week that is full on Acme's login, for three days more.
fn full_week(more: Value) -> Value {
    let mut week = json!({"unified-7d-utilization": "0.99"});
    let all = more.as_object().unwrap().clone();
    week.as_object_mut().unwrap().extend(all);
    week
}

fn refused_for_days() -> Value {
    full_week(json!({"unified-status": "rejected", "unified-7d-status": "rejected"}))
}

/// `s1` waits for a switcher with a login to go to, as Acme's reset is further off than a wait
/// holds for by itself (T5).
fn full_for_days() -> (World, std::process::Child) {
    let mut world = World::new();
    world.answer("s9", "globex", 5, NINE + 5 * HOUR, &json!({}));
    world.answer("s1", "acme", 12, RESET, &full_week(json!({})));
    sign_in(&world, "acme", Evidence::Switcher);
    world.pass(MINUTE);
    beat_of(
        &world,
        json!({"active": "acme", "holding": false, "targets": ["globex"]}),
    );
    assert_eq!(world.run(GATE, "s1").0, Some(10));
    let mut wait = world.start("wait", "s1");
    assert!(world.asleep(&mut wait), "{:?}", said(wait));
    (world, wait)
}

/// Exit 20 is the end of work that nobody sits at: a wait does not say it for the login that was
/// left while it only may still count, and that is over in a moment.
#[test]
fn a_wait_ends_for_no_far_reset_of_the_login_that_was_left_while_in_doubt() {
    // It looks after each step of the switch, but for the last; the refusal comes in one of them.
    for refused in [None, Some(1), Some(2), Some(3)] {
        let (mut world, mut wait) = full_for_days();
        beat(&world, "globex", false);
        let mut step = 0;
        switch_in_steps(&mut world, |world| {
            step += 1;
            if refused == Some(step) {
                world.answer("s1", "acme", 12, RESET, &refused_for_days());
            }
            if step < 3 {
                world.pass(15 * SECOND);
                assert!(world.asleep(&mut wait), "{refused:?} {step}");
            }
        });
        let from = world.now;
        world.pass(5 * SECOND);
        while world.asleep(&mut wait) {
            assert!(world.now - from < 3 * MINUTE, "{refused:?}");
            world.pass(15 * SECOND);
        }
        let (exit, out) = said(wait);
        assert!(
            exit == Some(0) && out.ends_with("Resume.\n"),
            "{exit:?} {out}"
        );
    }
}

/// The same for a request that took some minutes: the session asks after the refusal only.
#[test]
fn a_wait_that_begins_in_doubt_ends_for_no_far_reset_either() {
    let mut world = World::new();
    world.answer("s9", "globex", 5, NINE + 5 * HOUR, &json!({}));
    world.answer("s1", "acme", 12, RESET, &full_week(json!({})));
    sign_in(&world, "acme", Evidence::Switcher);
    world.pass(MINUTE);
    sign_in(&world, "globex", Evidence::Switcher);
    let switched = world.now;
    world.pass(5 * MINUTE);
    world.answer("s1", "acme", 12, RESET, &refused_for_days());
    world.pass(SECOND);
    assert_eq!(world.run(GATE, "s1").0, Some(10));
    let mut wait = world.start("wait", "s1");
    while world.asleep(&mut wait) {
        assert!(world.now - switched < 11 * MINUTE);
        world.pass(15 * SECOND);
    }
    let (exit, out) = said(wait);
    assert!(
        exit == Some(0) && out.ends_with("Resume.\n"),
        "{exit:?} {out}"
    );
    assert!(world.now - switched >= 10 * MINUTE);
}

/// How long until `wait` ends for a reset that is too far off.
fn too_far_after(world: &mut World, mut wait: std::process::Child) -> i64 {
    let from = world.now;
    while world.asleep(&mut wait) {
        assert!(world.now - from < 5 * MINUTE);
        world.pass(15 * SECOND);
    }
    let (exit, out) = said(wait);
    assert!(
        exit == Some(20) && out.contains("beyond --max-wait"),
        "{exit:?} {out}"
    );
    world.now - from
}

/// Where nobody says that the sessions went along, or it is the login of now that is full for
/// days, the reset is too far off all the same, once that is sure.
#[test]
fn a_wait_still_ends_for_a_reset_that_is_too_far_off() {
    let (mut world, wait) = full_for_days();
    beat(&world, "globex", false);
    sign_in(&world, "globex", Evidence::LoginFile);
    world.pass(15 * SECOND);
    let took = too_far_after(&mut world, wait);
    assert!((MINUTE..=3 * MINUTE).contains(&took), "{took}");

    for how in [Evidence::Switcher, Evidence::LoginFile] {
        let (mut world, wait) = full_for_days();
        let later = (NINE + 100 * HOUR) / 1000;
        let longer = full_week(json!({"unified-7d-reset": later.to_string()}));
        world.answer("s9", "globex", 5, NINE + 5 * HOUR, &longer);
        beat(&world, "globex", false);
        sign_in(&world, "globex", how.clone());
        world.pass(SECOND);
        // Of the login of now there is no doubt, which a gate names and its wait. The one before
        // holds to the pause that it began with, while that may count.
        assert_eq!(world.run(GATE, "s1").0, Some(10));
        let anew = world.start("wait", "s1");
        assert_eq!(too_far_after(&mut world, anew), 0, "{how:?}");
        world.pass(15 * SECOND);
        let took = too_far_after(&mut world, wait);
        let is_known = how == Evidence::Switcher;
        let most = if is_known { MINUTE } else { 3 * MINUTE };
        assert!(took <= most, "{how:?} {took}");
    }
}

/// The login that the switcher moved to is a point under its limit, and its week resets in days:
/// too far off to hold out for more room (A2). The wait says what both gates say (#897).
#[test]
fn a_point_of_room_is_room_where_the_reset_is_days_away() {
    let (mut world, mut wait) = full_for_days();
    let week = json!({"unified-7d-utilization": "0.97"});
    world.answer("s9", "globex", 5, NINE + 5 * HOUR, &week);
    beat(&world, "globex", false);
    sign_in(&world, "globex", Evidence::Switcher);
    world.pass(15 * SECOND);
    while world.asleep(&mut wait) {
        assert!(world.now < NINE + 5 * MINUTE);
        world.pass(15 * SECOND);
    }
    let (exit, out) = said(wait);
    assert!(
        exit == Some(0) && out.ends_with("Resume.\n"),
        "{exit:?} {out}"
    );
    assert_eq!(asked(&world), [Some(0); 2]);
}

/// Both windows of Acme's login are full, and the 5-hour one of Globex's is at 95% for an hour and
/// a half more: under its limit, and short of the points that are asked for so near a reset (A2).
/// Whoever asks first after the switch, with nothing but the pause on file to go on, has the
/// answer of all the others (#900).
#[test]
fn whoever_asks_first_after_a_switch_judges_all_that_was_full_before_it() {
    const STATUS: &str = "status --model opus";
    for first in ["wait", HOLD, STATUS] {
        let mut world = World::new();
        let week = json!({"unified-7d-utilization": "0.97"});
        world.answer("s9", "globex", 95, NINE + 90 * MINUTE, &week);
        world.answer("s1", "acme", 99, RESET, &full_week(json!({})));
        sign_in(&world, "acme", Evidence::Switcher);
        world.pass(MINUTE);
        assert_eq!(world.run(GATE, "s1").0, Some(10));
        sign_in(&world, "globex", Evidence::Switcher);
        world.pass(15 * SECOND);
        if first != "wait" {
            let (exit, out) = world.run(first, "s1");
            assert_eq!(exit, Some(10), "{first}: {out}");
        }
        let mut wait = world.start("wait", "s1");
        assert!(world.asleep(&mut wait), "{first}: {:?}", said(wait));
        for line in [STATUS, HOLD, STATUS] {
            let (exit, out) = world.run(line, "s1");
            assert_eq!(exit, Some(10), "{first}, {line}: {out}");
        }
        // They end together too, at the reset of that window.
        world.pass(90 * MINUTE);
        let (exit, out) = said(wait);
        assert_eq!(exit, Some(0), "{first}: {out}");
        assert_eq!(world.run(HOLD, "s1").0, Some(0), "{first}");
    }
}

/// One that stays on the login before, and works on: room until an answer comes more than a
/// quarter of an hour after the change, and from then on the pause of that login, to its reset.
#[test]
fn one_that_stays_is_held_by_its_first_answer_after_a_quarter_of_an_hour() {
    let mut world = full();
    switch(&mut world, Evidence::Switcher, &json!({}));
    let mut said = vec![];
    for minute in 1..=30 {
        world.pass(MINUTE);
        // It works for as long as it may.
        if said.last() != Some(&Some(10)) {
            // Another one says the same first: a level that did not move is stored for the login.
            world.answer("s2", "acme", 99, RESET, &json!({}));
            world.answer("s1", "acme", 99, RESET, &json!({}));
        }
        said.push(world.run(GATE, "s1").0);
        assert_eq!(world.run(HOLD, "s1").0, said[said.len() - 1], "{minute}");
    }
    let went = said.iter().take_while(|exit| **exit == Some(0)).count();
    assert_eq!(went, 14, "{said:?}");
    assert!(
        said[went..].iter().all(|exit| *exit == Some(10)),
        "{said:?}"
    );
    let left = RESET - world.now;
    let took = wait_over(&mut world, 5 * MINUTE, 5 * HOUR, |_| {});
    assert!((left..left + 15 * MINUTE).contains(&took), "{took}");
}

/// One whose request the login before refused is not sent into the next refusal at once, and does
/// not wait for that login's reset either. If it stays there for good it tries a few times, each
/// after twice as long, and is held then.
#[test]
fn one_that_is_refused_tries_again_a_few_times_and_settles() {
    let mut world = full();
    let changed = world.now;
    switch(&mut world, Evidence::Switcher, &refused());
    let (exit, out) = world.run(GATE, "s1");
    assert_eq!(exit, Some(10), "{out}");
    assert!(out.contains("acme still refused a request"), "{out}");
    let mut tries = vec![];
    while world.now < changed + 40 * MINUTE {
        world.pass(20 * SECOND);
        if world.run(HOLD, "s1").0 == Some(0) {
            tries.push((world.now - changed) / SECOND);
            world.answer("s2", "acme", 99, RESET, &refused());
            world.answer("s1", "acme", 99, RESET, &refused());
        }
    }
    assert!((3..=6).contains(&tries.len()), "{tries:?}");
    let last = *tries.last().unwrap();
    assert!((900..=1_800).contains(&last), "{tries:?}");
    let left = RESET - world.now;
    let took = wait_over(&mut world, 5 * MINUTE, 5 * HOUR, |_| {});
    assert!((left..left + 15 * MINUTE).contains(&took), "{took}");

    // One that did follow goes on after a minute, and its wait ends by itself.
    let mut world = full();
    let took = wait_over(&mut world, 15 * SECOND, 5 * MINUTE, |world| {
        switch(world, Evidence::Switcher, &refused());
    });
    assert!((45 * SECOND..=2 * MINUTE).contains(&took), "{took}");
}

/// All of the above beside a daemon, both ways.
#[test]
#[cfg_attr(
    not(feature = "online"),
    ignore = "a look is the same without `online`"
)]
fn everything_here_comes_out_the_same_beside_a_daemon() {
    common::limits::beside_a_daemon(&[]);
}
