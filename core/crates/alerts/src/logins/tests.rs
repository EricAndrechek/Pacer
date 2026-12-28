use pacer_domain::settings::SettingName;
use pacer_domain::{LoginEnd, Renew, UtcMs};
use serde_json::json;

use crate::testing::{NOON, Told, account, wants};
use crate::{DAY_MS, HOUR_MS, Login, Say, next_login};

fn acme(ends: UtcMs, signed_out: bool) -> Login {
    Login {
        end: LoginEnd {
            account: account("one"),
            ends,
            renew: Renew::Switcher(1),
            signed_out,
        },
        label: "Acme".into(),
        renew: "Renew with `cswap login 1`".into(),
    }
}

fn at(ms: i64) -> UtcMs {
    UtcMs(NOON.0 + ms)
}

fn said(say: &Say) -> Vec<String> {
    let posted = say.post.iter();
    posted
        .map(|notice| format!("{}: {}", notice.title, notice.body))
        .collect()
}

#[test]
fn a_login_is_told_of_three_days_and_a_day_before_it_ends_and_when_it_signed_out() {
    let mut told = Told::with(&[]);
    let ends = at(5 * DAY_MS);
    // Seen for the first time, it only says where it stands.
    assert!(said(&told.logins(NOON, &[acme(ends, false)])).is_empty());
    assert!(said(&told.logins(at(DAY_MS + HOUR_MS), &[acme(ends, false)])).is_empty());
    let three = at(2 * DAY_MS + HOUR_MS);
    let say = told.logins(three, &[acme(ends, false)]);
    assert_eq!(
        said(&say),
        ["Pacer: Acme login ends in 3 days: Renew with `cswap login 1` before then."]
    );
    let soon = say.post[0].id.clone();
    // Not again until the last day, also after a restart.
    assert!(said(&told.logins(at(3 * DAY_MS), &[acme(ends, false)])).is_empty());
    told.restart();
    assert!(said(&told.logins(at(3 * DAY_MS + HOUR_MS), &[acme(ends, false)])).is_empty());
    assert_eq!(told.memory.showing(), std::slice::from_ref(&soon));

    // The last day takes the place of the one before.
    let say = told.logins(at(4 * DAY_MS + HOUR_MS), &[acme(ends, false)]);
    assert_eq!(
        said(&say),
        ["Pacer: Acme login ends in 23 hours: Renew with `cswap login 1` before then."]
    );
    assert_eq!(say.withdraw, [soon]);
    let ending = say.post[0].id.clone();
    assert!(ending.starts_with("login/"));
    assert!(said(&told.logins(at(4 * DAY_MS + 2 * HOUR_MS), &[acme(ends, false)])).is_empty());
    told.restart();
    assert!(said(&told.logins(at(5 * DAY_MS + HOUR_MS), &[acme(ends, false)])).is_empty());
    assert_eq!(told.memory.showing(), std::slice::from_ref(&ending));

    // Its last token ended: signed out, and what was said before is not true any more.
    let out = told.logins(at(5 * DAY_MS + 9 * HOUR_MS), &[acme(ends, true)]);
    assert_eq!(
        said(&out),
        ["Pacer: Acme signed out: Renew with `cswap login 1`."]
    );
    assert_eq!(out.withdraw, [ending]);
    let signed_out = out.post[0].id.clone();
    assert!(said(&told.logins(at(6 * DAY_MS), &[acme(ends, true)])).is_empty());
    // A refusal that turns out to be none takes it back, and is told once all the same.
    let back = told.logins(at(6 * DAY_MS + HOUR_MS), &[acme(ends, false)]);
    assert_eq!((said(&back).len(), back.withdraw), (0, vec![signed_out]));
    assert!(said(&told.logins(at(6 * DAY_MS + 2 * HOUR_MS), &[acme(ends, true)])).is_empty());

    // Signed in again: another login, told of before its own end.
    let renewed = at(35 * DAY_MS);
    assert!(said(&told.logins(at(7 * DAY_MS), &[acme(renewed, false)])).is_empty());
    let say = told.logins(at(32 * DAY_MS + HOUR_MS), &[acme(renewed, false)]);
    assert_eq!(said(&say).len(), 1);
}

/// What a version before this one kept: it told of the last day alone.
#[test]
fn what_was_told_by_the_version_before_is_not_told_again() {
    let mut told = Told::with(&[]);
    let ends = at(DAY_MS - HOUR_MS);
    told.logins(NOON, &[acme(ends, false)]);
    let kept = serde_json::to_value(&told.memory).unwrap();
    assert_eq!(kept["logins"][0]["told"], "ending");
    told.memory = serde_json::from_value(kept).unwrap();
    assert!(said(&told.logins(at(HOUR_MS), &[acme(ends, false)])).is_empty());
}

#[test]
fn a_login_first_seen_close_to_its_end_is_told_of_at_once() {
    let mut told = Told::with(&[]);
    let ends = at(5 * HOUR_MS);
    assert_eq!(
        said(&told.logins(NOON, &[acme(ends, false)])),
        ["Pacer: Acme login ends in 5 hours: Renew with `cswap login 1` before then."]
    );
    // Ended, and its sessions go on for a while.
    assert!(said(&told.logins(at(6 * HOUR_MS), &[acme(ends, false)])).is_empty());
    let say = told.logins(at(9 * HOUR_MS), &[acme(ends, true)]);
    assert_eq!(
        said(&say),
        ["Pacer: Acme signed out: Renew with `cswap login 1`."]
    );
    // One first seen signed out says that alone.
    let mut told = Told::with(&[]);
    let say = told.logins(at(9 * HOUR_MS), &[acme(ends, true)]);
    assert_eq!(
        said(&say),
        ["Pacer: Acme signed out: Renew with `cswap login 1`."]
    );
}

#[test]
fn with_alert_login_off_neither_is_told_and_what_was_is_taken_back() {
    let off = [(SettingName::AlertLogin, json!({ "on": false }))];
    let mut told = Told::with(&[]);
    let ends = at(3 * DAY_MS);
    let soon = told.logins(NOON, &[acme(ends, false)]);
    assert_eq!(said(&soon).len(), 1);
    let ending = told.logins(at(2 * DAY_MS + HOUR_MS), &[acme(ends, false)]);
    assert_eq!(said(&ending).len(), 1);
    told.wants = wants(&off);
    let say = told.logins(at(2 * DAY_MS + 2 * HOUR_MS), &[acme(ends, false)]);
    assert_eq!(
        (said(&say).len(), say.withdraw),
        (0, vec![ending.post[0].id.clone()])
    );
    // Signed out while it is off: nothing.
    let say = told.logins(at(4 * DAY_MS), &[acme(ends, true)]);
    assert_eq!(say, Say::default());
    // A parked one too, whoever renews it.
    let mut parked = acme(at(4 * DAY_MS + 5 * HOUR_MS), false);
    parked.end.account = account("two");
    parked.renew = "Renew with `cswap login 2`".into();
    let say = told.logins(at(4 * DAY_MS), &[acme(ends, true), parked.clone()]);
    assert_eq!(say, Say::default());
    // Turned on again, it says where each stands.
    told.wants = wants(&[]);
    let say = told.logins(at(4 * DAY_MS + HOUR_MS), &[acme(ends, true), parked]);
    assert_eq!(
        said(&say),
        [
            "Pacer: Acme signed out: Renew with `cswap login 1`.",
            "Pacer: Acme login ends in 4 hours: Renew with `cswap login 2` before then."
        ]
    );
}

#[test]
fn a_computer_that_slept_through_the_day_before_says_what_came_of_it() {
    // It woke after the end, with a token still good.
    let mut told = Told::with(&[]);
    let ends = at(4 * DAY_MS);
    told.logins(NOON, &[acme(ends, false)]);
    let say = told.logins(at(4 * DAY_MS + HOUR_MS), &[acme(ends, false)]);
    assert_eq!(
        said(&say),
        [
            "Pacer: Acme login ended: Its sessions stop when its last token ends. Renew with \
             `cswap login 1`."
        ]
    );
    // It woke once the account was signed out: that alone.
    let mut told = Told::with(&[]);
    told.logins(NOON, &[acme(ends, false)]);
    let say = told.logins(at(5 * DAY_MS), &[acme(ends, true)]);
    assert_eq!(
        said(&say),
        ["Pacer: Acme signed out: Renew with `cswap login 1`."]
    );
}

#[test]
fn logins_that_nobody_looked_at_yet_change_nothing() {
    let mut told = Told::with(&[]);
    let ends = at(4 * DAY_MS);
    told.logins(NOON, &[acme(ends, false)]);
    let before = told.memory.clone();
    told.judge(at(3 * DAY_MS + HOUR_MS), &[], None);
    assert_eq!(told.memory, before);
    // Nor do logins that are not there any more, as while limits are off: told once all the same.
    told.logins(at(3 * DAY_MS + HOUR_MS), &[]);
    assert_eq!(told.memory, before);
    let say = told.logins(at(3 * DAY_MS + 2 * HOUR_MS), &[acme(ends, false)]);
    assert_eq!(said(&say).len(), 1);
    // A month after its end it is forgotten.
    told.logins(at(40 * DAY_MS), &[]);
    assert!(told.memory.showing().is_empty());
}

#[test]
fn the_next_moment_to_look_is_three_days_or_a_day_before_an_end() {
    let logins = [acme(at(4 * DAY_MS), false), acme(at(2 * DAY_MS), true)];
    assert_eq!(next_login(&logins, NOON), Some(at(DAY_MS)));
    assert_eq!(next_login(&logins, at(DAY_MS)), Some(at(3 * DAY_MS)));
    assert_eq!(next_login(&logins, at(3 * DAY_MS)), None);
}
