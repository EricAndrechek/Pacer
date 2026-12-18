use pacer_domain::{Fact, LimitReading, LimitScope, LoginId, SourceId, UtcMs, WindowId, WriterId};

use super::super::generate::{self, START};
use super::{Open, apply, batch, ok};
use crate::{Topic, Views};

const FOREVER: UtcMs = UtcMs(i64::MAX);

fn shares(readings: &[LimitReading]) -> Vec<Option<f64>> {
    readings
        .iter()
        .map(|reading| reading.amount.used_fraction())
        .collect()
}

fn history(store: &dyn Views, of: &LimitReading) -> Vec<Option<f64>> {
    shares(&ok(store.limit_history(&of.limit(), UtcMs(0))).value)
}

/// A day's allowance for each model, say, all in the window `day`.
pub fn one_window_can_hold_several(open: Open) {
    let store = open();
    let of_model = |model: &str, percent| LimitReading {
        window: WindowId::new("day"),
        scope: LimitScope::Model,
        scope_of: Some(model.into()),
        ..generate::reading(START, percent)
    };
    let (pro, flash) = (of_model("pro", 99), of_model("flash", 2));
    let whole = LimitReading {
        window: WindowId::new("day"),
        ..generate::reading(START, 40)
    };
    for reading in [&pro, &flash, &whole] {
        apply(&*store, batch([reading.clone().into()]));
    }
    let latest = ok(store.latest_limits(None, FOREVER)).value;
    assert_eq!(shares(&latest), [Some(0.4), Some(0.02), Some(0.99)]);
    for reading in [&pro, &flash, &whole] {
        assert_eq!(
            history(&*store, reading),
            [reading.amount.used_fraction()],
            "{reading:?}"
        );
    }
}

/// A statusline does not say whose limit it shows. Two sessions of one account show
/// the same one, which only comes out when their account is learned.
pub fn a_reading_finds_its_account_later(open: Open) {
    let store = open();
    let account = generate::account(0);
    let in_session = |n, at, percent| LimitReading {
        account: None,
        session: Some(generate::session(n)),
        ..generate::reading(at, percent)
    };
    let (first, second) = (in_session(0, START, 40), in_session(1, START + 20_000, 41));
    let by_login = LimitReading {
        account: None,
        login: Some(LoginId::new("desktop")),
        writer: WriterId::new("w2"),
        source: SourceId::new("poll"),
        ..generate::reading(START, 43)
    };
    let facts = [&first, &second, &by_login].map(|reading| Fact::from(reading.clone()));
    apply(&*store, batch(facts));
    let unknown = ok(store.latest_limits(None, FOREVER)).value;
    assert_eq!(shares(&unknown), [Some(0.43), Some(0.4), Some(0.41)]);
    assert!(unknown.iter().all(|reading| reading.account.is_none()));
    assert_eq!(ok(store.latest_limits(Some(&account), FOREVER)).value, []);
    assert_eq!(history(&*store, &first).len(), 3);

    let links = [Some(generate::session(0)), Some(generate::session(1)), None].map(|session| {
        let mut link = generate::link(START - 900, account.clone(), session);
        if link.session.is_none() {
            (link.login, link.writer) = (by_login.login.clone(), by_login.writer.clone());
        }
        Fact::from(link)
    });
    let changed = apply(&*store, batch(links));
    assert!(changed.topics.contains(&Topic::Limits));
    // Read once more, by a source that now names the account.
    let again = generate::reading(START + 20_000, 41);
    apply(&*store, batch([again.clone().into()]));

    let latest = ok(store.latest_limits(Some(&account), FOREVER)).value;
    assert_eq!(shares(&latest), [Some(0.43), Some(0.41)]);
    assert!(
        latest
            .iter()
            .all(|one| one.account.as_ref() == Some(&account))
    );
    assert_eq!(history(&*store, &again), [Some(0.43), Some(0.41)]);
    assert_eq!(history(&*store, &first), []);
}

pub fn a_reading_from_the_future_hides_nothing(open: Open) {
    let store = open();
    let wrong = generate::reading(START + 400 * 24 * 3_600_000, 1);
    let facts = [generate::reading(START, 97), wrong].map(Fact::from);
    apply(&*store, batch(facts));
    let latest = |until| shares(&ok(store.latest_limits(None, until)).value);
    assert_eq!(latest(UtcMs(START)), [Some(0.97)]);
    assert_eq!(latest(UtcMs(START - 1)), []);
    assert_eq!(latest(FOREVER), [Some(0.01)]);
}
