//! Work that takes another model while a wait lasts: a pause that does not stop that one is over at
//! the next look that is judged.

use super::*;

const ENDS: i64 = 15_000;

/// The limit of everything and that of one model, both of the same login.
fn windows(account: &str, every: f64, own: f64) -> Vec<Window> {
    let of = |id: &str, percent: f64| Window {
        account: account.to_owned(),
        half_hour: Some(0.0),
        ..window(id, percent, Some(ENDS))
    };
    vec![of("every", every), of("own", own)]
}

/// `model` is stopped by a limit of its own (`large`), or only by that of everything.
fn seen<'a>(windows: &'a [Window], model: &str, login_ahead: Option<&'a str>) -> Look<'a> {
    let most = if model == "large" { 2 } else { 1 };
    Look {
        now: START,
        windows,
        binding: &windows[..most],
        others: &[],
        follows_login: true,
        heartbeat: None,
        login_ahead,
    }
}

fn judged(wait: &mut Wait, model: &str) {
    wait.judges_by(model, |stop| model == "large" || stop.id == "every");
}

fn paused_by(id: &str) -> Wait {
    let mut wait = Wait::new(RULES, None);
    judged(&mut wait, "large");
    let (every, own) = if id == "every" {
        (99.0, 10.0)
    } else {
        (10.0, 99.0)
    };
    assert_eq!(
        wait.look(&seen(&windows("acme", every, own), "large", None))
            .end,
        None
    );
    assert_eq!(wait.held().unwrap().stop.id, id);
    wait
}

#[test]
fn the_pause_of_another_model_ends_with_it() {
    let full = windows("acme", 10.0, 99.0);
    let mut wait = paused_by("own");
    judged(&mut wait, "large");
    assert_eq!(wait.look(&seen(&full, "large", None)).end, None);
    judged(&mut wait, "small");
    let label = full[1].label.clone();
    let end = End::Resumed(Resumed::OtherModel { label });
    assert_eq!(wait.look(&seen(&full, "small", None)).end, Some(end));
    // For work that waits for spare capacity, it is no longer beneath.
    let mut wait = paused_by("own");
    judged(&mut wait, "small");
    assert_eq!(wait.aside(&seen(&full, "small", None)), None);
}

/// One that stops the new model as well goes on, and one of its own takes its place.
#[test]
fn a_pause_that_stops_the_new_model_too_stays() {
    let mut wait = paused_by("every");
    judged(&mut wait, "small");
    let step = wait.look(&seen(&windows("acme", 99.0, 10.0), "small", None));
    assert_eq!((step.end, step.says), (None, vec![]));
    assert_eq!(wait.held().unwrap().stop.id, "every");

    let mut wait = paused_by("own");
    judged(&mut wait, "small");
    let step = wait.look(&seen(&windows("acme", 99.0, 99.0), "small", None));
    assert_eq!(step.end, None);
    assert!(
        step.says
            .iter()
            .any(|say| matches!(say, Say::Waiting { .. }))
    );
    assert_eq!(wait.held().unwrap().stop.id, "every");
}

/// Until the limits of the new login are read nothing is judged, and what was chosen meanwhile
/// counts then.
#[test]
fn a_model_that_changes_with_the_login_is_judged_once_that_is_read() {
    let old = windows("acme", 10.0, 99.0);
    for (chosen, ends) in [("small", true), ("large", false)] {
        let mut wait = paused_by("own");
        judged(&mut wait, "small");
        assert_eq!(wait.look(&seen(&old, "small", Some("globex"))).end, None);
        judged(&mut wait, chosen);
        let step = wait.look(&seen(&old, chosen, None));
        assert_eq!(step.end.is_some(), ends, "{chosen}");
    }
    let mut wait = paused_by("own");
    judged(&mut wait, "small");
    let step = wait.look(&seen(&windows("globex", 10.0, 99.0), "small", None));
    let switched = |end: &End| matches!(end, End::Resumed(Resumed::Switched { .. }));
    assert!(step.end.as_ref().is_some_and(switched), "{:?}", step.end);
}
