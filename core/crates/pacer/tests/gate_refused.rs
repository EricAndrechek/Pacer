//! The gate where the server refuses and says neither how much of a window is used nor until when
//! (#899): which window that is of, how long it stands, and what lifts it.

#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

mod common;

use common::limits::{HOUR, MINUTE, NINE, World, said};
use serde_json::{Value, json};

const GATE: &str = "gate --model opus";
const SECOND: i64 = 1_000;
/// When the windows of the first answer reset.
const RESET: i64 = NINE + 10 * MINUTE;
/// The windows of an account, and the week of one model, as an answer names them.
const WINDOWS: [&str; 3] = ["5h", "7d", "7d_opus"];

/// An answer that has `window` at 72% until the reset, and the other two in room for days.
fn used(window: &str) -> Value {
    let mut all = json!({});
    for name in WINDOWS {
        let (used, resets) = match name == window {
            true => ("0.72", RESET),
            false => ("0.1", NINE + 100 * HOUR),
        };
        all[format!("unified-{name}-utilization")] = json!(used);
        all[format!("unified-{name}-reset")] = json!((resets / 1000).to_string());
    }
    all
}

/// The same, where the server refuses `window` and says no more of it.
fn refused(window: &str) -> Value {
    let mut all = used(window);
    all["unified-status"] = json!("rejected");
    all[format!("unified-{window}-status")] = json!("rejected");
    for field in ["utilization", "reset"] {
        all.as_object_mut()
            .unwrap()
            .insert(format!("unified-{window}-{field}"), Value::Null);
    }
    all
}

/// `window` was reset a minute ago, and the first request after that is refused just now.
fn refused_after_the_reset(window: &str) -> World {
    let mut world = World::new();
    world.answer("s1", "acme", 72, RESET, &used(window));
    world.pass(11 * MINUTE);
    let (exit, out) = world.run(GATE, "s1");
    assert_eq!(exit, Some(0), "{window}: {out}");
    world.answer("s1", "acme", 0, 0, &refused(window));
    world.pass(SECOND);
    world
}

#[test]
fn a_refusal_right_after_a_reset_is_a_pause_for_a_quarter_of_an_hour() {
    for window in WINDOWS {
        let mut world = refused_after_the_reset(window);
        let (exit, out) = world.run(GATE, "s1");
        assert_eq!(exit, Some(10), "{window}: {out}");
        // A wait ends when nobody knows any better than to try, and no later: with it a gate that
        // holds the pause, and a bare one.
        let mut wait = world.start("wait", "s1");
        let mut slept = 0;
        while world.asleep(&mut wait) {
            slept += 15 * SECOND;
            assert!(slept <= 16 * MINUTE, "{window}");
            world.pass(15 * SECOND);
        }
        let (exit, out) = said(wait);
        assert_eq!(exit, Some(0), "{window}: {out}");
        assert!(slept >= 14 * MINUTE + 45 * SECOND, "{window}: {slept}");
        assert_eq!(world.run(GATE, "s1").0, Some(0), "{window}");
    }
}

#[test]
fn a_request_that_goes_through_lifts_it() {
    for window in WINDOWS {
        let mut world = refused_after_the_reset(window);
        assert_eq!(world.run(GATE, "s1").0, Some(10), "{window}");
        let mut wait = world.start("wait", "s1");
        assert!(world.asleep(&mut wait), "{window}: {:?}", said(wait));
        world.pass(15 * SECOND);
        assert!(world.asleep(&mut wait), "{window}: {:?}", said(wait));
        // The first answer of the window that is open now.
        let mut open = used(window);
        open[format!("unified-{window}-utilization")] = json!("0.01");
        open[format!("unified-{window}-reset")] = json!(((NINE + 100 * HOUR) / 1000).to_string());
        world.answer("s2", "acme", 1, 0, &open);
        world.pass(15 * SECOND);
        let (exit, out) = said(wait);
        assert_eq!(exit, Some(0), "{window}: {out}");
        assert_eq!(world.run(GATE, "s1").0, Some(0), "{window}");
    }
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
