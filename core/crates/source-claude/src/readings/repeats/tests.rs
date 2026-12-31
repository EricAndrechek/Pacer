use pacer_domain::{
    Amount, Extras, LimitScope, ProviderId, SourceId, WindowId, WindowKind, WriterId,
};

use super::*;

const MINUTE: i64 = 60_000;
const HOURS_5: i64 = 5 * 60 * MINUTE;

fn reading(at: i64, percent: u32, resets: Option<i64>) -> LimitReading {
    LimitReading {
        provider: ProviderId::new("claude-code"),
        writer: WriterId::new("w1"),
        other_writers: vec![],
        at: UtcMs(at),
        undated: false,
        source: SourceId::new("plugin"),
        account: Some(AccountId::in_realm("anthropic", "acme")),
        linked: false,
        session: None,
        unheard: false,
        login: None,
        window: WindowId::new("five_hour"),
        label: None,
        kind: WindowKind::Rolling,
        length_ms: Some(HOURS_5),
        scope: LimitScope::Account,
        scope_of: None,
        scope_is_number: false,
        amount: Amount::share(f64::from(percent) / 100.0),
        step: None,
        low_by: None,
        starts: None,
        resets: resets.map(UtcMs),
        at_end: vec![],
        refusing: Some(false),
        binding: None,
        severity: None,
        extras: Extras::default(),
    }
}

/// Whose the answer to `s1` was that came at `at`.
fn link(at: i64, account: &str) -> AccountLink {
    AccountLink {
        provider: ProviderId::new("claude-code"),
        writer: WriterId::new("w1"),
        at: UtcMs(at),
        account: Some(AccountId::in_realm("anthropic", account)),
        session: Some(SessionId::new("s1")),
        login: None,
        evidence: pacer_domain::Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    }
}

/// The minutes and levels that are stored, for readings taken in this order.
fn stored(readings: impl IntoIterator<Item = LimitReading>) -> Vec<(i64, f64)> {
    let mut repeats = Repeats::default();
    let mut stored = Vec::new();
    for reading in readings {
        stored.extend(repeats.take(reading));
    }
    stored
        .iter()
        .map(|r| (r.at.0 / MINUTE, r.amount.used_fraction().unwrap() * 100.0))
        .collect()
}

#[test]
fn a_level_is_stored_when_it_moves_with_the_last_of_the_one_before() {
    let levels = [41, 41, 41, 42, 42, 42, 43];
    let taken = (0..)
        .zip(levels)
        .map(|(minute, level)| reading(minute * MINUTE, level, None));
    let moves = [(0, 41.0), (2, 41.0), (3, 42.0), (5, 42.0), (6, 43.0)];
    assert_eq!(stored(taken), moves);
}

#[test]
fn a_level_that_stays_is_stored_now_and_then() {
    let taken = (0..20).map(|half| reading(half * MINUTE / 2, 41, None));
    assert_eq!(stored(taken), [(0, 41.0), (5, 41.0)]);
}

/// Its times differ in every answer. One cycle is one cycle all the same, and the next
/// is another even at the same level.
#[test]
fn the_last_reading_before_a_reset_is_kept() {
    let reset = 300 * MINUTE;
    let taken = [
        reading(296 * MINUTE, 99, Some(reset + 417)),
        reading(298 * MINUTE, 99, Some(reset - 1_000)),
        reading(299 * MINUTE, 99, Some(reset + 2)),
        reading(301 * MINUTE, 99, Some(reset + HOURS_5)),
    ];
    assert_eq!(stored(taken), [(296, 99.0), (299, 99.0), (301, 99.0)]);
}

/// Review, finding 3: what tells it from the login before is when its windows reset.
#[test]
fn another_login_at_the_same_level_is_news() {
    let nameless = |minute: i64, resets: i64| LimitReading {
        account: None,
        session: Some(SessionId::new("s1")),
        ..reading(minute * MINUTE, 41, Some(resets * MINUTE))
    };
    let taken = [nameless(0, 200), nameless(1, 200), nameless(2, 260)];
    assert_eq!(stored(taken), [(0, 41.0), (1, 41.0), (2, 41.0)]);
}

/// Two sessions at one level, and only the second one is of the model that it counts. Found
/// by random days (`gate/tests/truth.rs`).
#[test]
fn the_model_of_a_number_is_news_at_the_same_level() {
    let of = |minute: i64, label: Option<&str>| LimitReading {
        scope: LimitScope::Model,
        scope_of: Some("1".into()),
        scope_is_number: true,
        label: label.map(str::to_owned),
        ..reading(minute * MINUTE, 100, None)
    };
    let model = Some("claude-opus-5-5");
    let taken = [of(0, None), of(1, model), of(2, None), of(3, model)];
    assert_eq!(stored(taken), [(0, 100.0), (1, 100.0)]);
}

#[test]
fn a_refusal_at_the_same_level_is_news() {
    let refused = LimitReading {
        refusing: Some(true),
        binding: None,
        severity: None,
        ..reading(MINUTE, 100, None)
    };
    let taken = [reading(0, 100, None), refused];
    assert_eq!(stored(taken).len(), 2);
}

#[test]
fn an_answer_that_was_overtaken_does_not_become_the_latest() {
    let taken = [
        reading(2 * MINUTE, 43, None),
        reading(MINUTE, 42, None),
        reading(MINUTE, 43, None),
        reading(3 * MINUTE, 43, None),
        reading(4 * MINUTE, 44, None),
    ];
    assert_eq!(stored(taken), [(2, 43.0), (1, 42.0), (3, 43.0), (4, 44.0)]);
}

/// A clock that was ahead told the first two. What comes after it was set back is new,
/// and told as new.
#[test]
fn a_clock_that_was_set_back_holds_nothing_back() {
    let taken = [
        reading(900 * MINUTE, 41, None),
        reading(901 * MINUTE, 41, None),
        reading(100 * MINUTE, 41, None),
        reading(101 * MINUTE, 41, None),
        reading(102 * MINUTE, 42, None),
    ];
    assert_eq!(
        stored(taken),
        [(900, 41.0), (100, 41.0), (101, 41.0), (102, 42.0)]
    );
    // Nor is the statusline silent until the day comes that the clock named.
    let mut repeats = Repeats::default();
    let session = Some(SessionId::new("s1"));
    repeats.is_new_link(&link(900 * MINUTE, "acme"), false, |_| None);
    let drawn = |at: i64| LimitReading {
        account: None,
        session: session.clone(),
        ..reading(at * MINUTE, 41, None)
    };
    assert_eq!(repeats.take(drawn(902)), []);
    assert_eq!(repeats.take(drawn(100)).len(), 1);
}

#[test]
fn what_was_held_is_there_for_who_asks_once() {
    let mut repeats = Repeats::default();
    repeats.take(reading(0, 41, None));
    assert_eq!(repeats.take(reading(2 * MINUTE, 41, None)), []);
    let rest = repeats.rest();
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].at, UtcMs(2 * MINUTE));
    assert_eq!(repeats.rest(), []);
}

#[test]
fn what_is_remembered_does_not_grow() {
    let mut repeats = Repeats::default();
    for hour in 0..10_000 {
        let mut one = reading(hour * 60 * MINUTE, 41, None);
        one.account = None;
        one.session = Some(SessionId::new(format!("s{hour}")));
        repeats.take(one);
    }
    assert!(repeats.limits.len() <= MANY + 1);
}

/// The account of a session is told once, and again where the computer left that login: whether
/// the session stayed there is known by when it answered, so its first answer after the change
/// says something, each that refused it, and the first that was on its way for no change. And at
/// its first answer after each change that follows.
#[test]
fn a_session_that_is_still_on_a_login_that_was_left_is_told_of_again() {
    const LEFT: i64 = 100;
    // The minute of an answer, and whether it was a refusal: those that are told, where the
    // computer changed its login at each of `changes` and left this one at the first.
    let told_after = |answers: &[(i64, bool)], changes: &[i64]| {
        let mut repeats = Repeats::default();
        let is_new = |&&(at, is_refused): &&(i64, bool)| {
            let mut known = changes.iter().map(|change| UtcMs(change * MINUTE));
            let left = known.next().filter(|left| left.0 <= at * MINUTE);
            let last = known.rfind(|change| change.0 <= at * MINUTE);
            let changed = last.or(left);
            let moments = left.zip(changed);
            let moments = moments.map(|(left, changed)| Moments { left, changed });
            repeats.is_new_link(&link(at * MINUTE, "acme"), is_refused, |_| moments)
        };
        let new: Vec<_> = answers.iter().filter(is_new).map(|(at, _)| *at).collect();
        new
    };
    let told = |answers: &[(i64, bool)], left: Option<i64>| told_after(answers, left.as_slice());
    let answers = [90, 95, 100, 101, 110, 115, 116, 117, 200, 900].map(|at| (at, false));
    assert_eq!(told(&answers, None), [90]);
    assert_eq!(told(&answers, Some(LEFT)), [90, 100, 116]);
    let refused = answers.map(|(at, _)| (at, at >= 101));
    assert_eq!(told(&refused, Some(LEFT)), [90, 100, 101, 110, 115, 116]);
    // It answered nothing in between.
    assert_eq!(
        told(&[(90, false), (400, false), (401, false)], Some(LEFT)),
        [90, 400]
    );
    // Once more at each later change, whichever login it is to, however many answers there are.
    let many: Vec<_> = (90..900).map(|at| (at, false)).collect();
    let told_of = |changes: &[i64]| told_after(&many, changes);
    assert_eq!(told_of(&[LEFT]), [90, 100, 116]);
    assert_eq!(told_of(&[LEFT, 300]), [90, 100, 116, 300]);
    assert_eq!(
        told_of(&[LEFT, 105, 300, 301]),
        [90, 100, 105, 116, 300, 301]
    );
}
