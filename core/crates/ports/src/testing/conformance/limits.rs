use pacer_domain::{
    AccountLink, Amount, Fact, LimitModel, LimitReading, LimitScope, LoginId, Record, SessionId,
    SourceId, UtcMs, WindowId, WriterId,
};

use super::super::generate::{self, START};
use super::{Open, RULES, apply, batch, ok, usage};
use crate::{ChangeSet, Cursor, Dim, Filter, Readings, Store, Topic, Views, WriterRole};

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

pub fn every_window_that_is_open_has_its_last_reading(open: Open) {
    let store = open();
    const MINUTE: i64 = 60_000;
    let of_a_session = |minute: i64, percent, resets: i64| LimitReading {
        account: None,
        session: Some(SessionId::new("s1")),
        resets: Some(UtcMs(START + resets)),
        ..generate::reading(START + minute * MINUTE, percent)
    };
    // The session went to another login and back, and the server is not exact.
    let (one, other) = (120 * MINUTE, 90 * MINUTE);
    let facts = [
        of_a_session(1, 60, one),
        of_a_session(5, 99, one - 300),
        of_a_session(10, 3, other),
        of_a_session(20, 7, other + 200),
        of_a_session(95, 99, one + 400),
    ];
    apply(&*store, batch(facts.map(Fact::from)));
    let last = |minute| shares(&ok(store.open_limits(UtcMs(START + minute * MINUTE))).value);
    assert_eq!(last(0), []);
    assert_eq!(last(30), [Some(0.07), Some(0.99)]);
    assert_eq!(last(100), [Some(0.99)]);
    assert_eq!(last(121), []);
}

pub fn a_window_that_is_over_has_the_highest_that_was_said(open: Open) {
    let store = open();
    const MINUTE: i64 = 60_000;
    let read = |minute: i64, percent, ends: i64| LimitReading {
        resets: Some(UtcMs(START + ends)),
        ..generate::reading(START + minute * MINUTE, percent)
    };
    let (one, two) = (START + 300 * MINUTE, START + 600 * MINUTE);
    let (one, two) = (UtcMs(one).nearest_minute(), UtcMs(two).nearest_minute());
    let (first, second) = (one.0 - START, two.0 - START);
    let not_ours = LimitReading {
        account: None,
        session: Some(SessionId::new("s1")),
        ..read(20, 77, first)
    };
    let amounts = LimitReading {
        amount: Amount {
            used: Some(45.0),
            total: Some(50.0),
            ..Amount::default()
        },
        ..read(320, 0, second)
    };
    let without_an_end = LimitReading {
        resets: None,
        ..generate::reading(START + 330 * MINUTE, 99)
    };
    let facts = [
        read(10, 40, first),
        // The server is not exact, and another source says less of it later.
        read(30, 93, first - 300),
        LimitReading {
            source: SourceId::new("another"),
            ..read(40, 92, first + 400)
        },
        not_ours,
        read(310, 60, second),
        amounts,
        without_an_end,
    ];
    apply(&*store, batch(facts.map(Fact::from)));
    let ended = |from: i64, to: i64| {
        let found = ok(store.ended_limits(UtcMs(from)..UtcMs(to))).value;
        let found = found.into_iter();
        let found = found.map(|it| (it.limit.account.is_some(), it.ended, it.highest));
        found.collect::<Vec<_>>()
    };
    // Those that nobody knows the account of come first.
    let of_one = [(false, one, 0.77), (true, one, 0.93)];
    let of_two = (true, two, 0.9);
    assert_eq!(ended(i64::MIN, one.0), []);
    assert_eq!(ended(i64::MIN, one.0 + 1), of_one);
    assert_eq!(
        ended(i64::MIN, i64::MAX),
        [of_one.to_vec(), vec![of_two]].concat()
    );
    assert_eq!(ended(one.0, two.0), of_one);
    assert_eq!(ended(one.0 + 1, two.0 + 1), [of_two]);
}

/// What a number counts stays known when a later copy of the same minute does not say it.
pub fn a_number_keeps_every_model_seen(open: Open) {
    let store = open();
    let of_number = |at, label: Option<&str>| LimitReading {
        scope: LimitScope::Model,
        scope_of: Some("7".into()),
        scope_is_number: true,
        label: label.map(String::from),
        ..generate::reading(at, 99)
    };
    let named = LimitReading {
        scope_of: Some("flash".into()),
        scope_is_number: false,
        label: Some("Flash 2".into()),
        ..of_number(START, None)
    };
    let models = || {
        let models = ok(store.limit_models()).value;
        models.into_iter().map(|it| it.model).collect::<Vec<_>>()
    };
    let facts = [of_number(START + 20, None), named].map(Fact::from);
    apply(&*store, batch(facts));
    assert_eq!(models(), Vec::<String>::new());
    // It loses to the one that is there, and is news all the same.
    let before = ok(store.revision());
    let changed = apply(&*store, batch([of_number(START, Some("pro")).into()]));
    assert_eq!(changed.topics, [Topic::Limits]);
    assert!(changed.revision > before);
    apply(
        &*store,
        batch([of_number(START + 60_000, Some("mini")).into()]),
    );
    assert_eq!(models(), ["mini", "pro"]);
    let again = apply(&*store, batch([of_number(START, Some("pro")).into()]));
    assert_eq!((again.unchanged, again.topics), (1, vec![]));
    let first = ok(store.limit_models()).value.remove(0);
    let expected = LimitModel {
        provider: generate::provider(),
        number: "7".into(),
        model: "mini".into(),
    };
    assert_eq!(first, expected);
}

fn says(store: &dyn Store, now: i64) -> ChangeSet {
    let mut ledger = ok(store.writer(WriterRole::Command));
    ok(ledger.clock_says(UtcMs(now), &RULES))
}

const HOUR: i64 = 3_600_000;

/// For an hour the clock was three days ahead. When those three days are over, what was
/// heard meanwhile is the newest, and not what it said then.
pub fn a_clock_that_was_ahead_hides_nothing_later(open: Open) {
    let store = open();
    let mine = |at, percent| LimitReading {
        writer: store.id().clone(),
        ..generate::reading(at, percent)
    };
    let theirs = LimitReading {
        source: SourceId::new("poll"),
        ..generate::reading(START + 72 * HOUR, 41)
    };
    let link = |at, account| AccountLink {
        writer: store.id().clone(),
        ..generate::link(at, generate::account(account), None)
    };
    let used = |at, name: &str| {
        let id = super::id(name);
        let mut request = generate::request(at, id, 1);
        (request.writer, request.session) = (store.id().clone(), None);
        Fact::from(request)
    };
    let ahead = START + 72 * HOUR;
    assert_eq!(says(&*store, START), ChangeSet::default());
    let right = [mine(START, 40).into(), link(START, 0).into()];
    apply(&*store, batch(right));
    let wrong = [
        mine(ahead + 60_000, 50).into(),
        mine(ahead, 45).into(),
        theirs.clone().into(),
        link(ahead + 1, 1).into(),
        used(ahead + 2 * HOUR, "r1"),
    ];
    // Before anybody was told of, and since: the last of these may be of either.
    let dates = [START + 1, START + HOUR / 2, START + 2 * HOUR];
    let names = ["r2", "r3", "r4"];
    let used_right = dates.iter().zip(names).map(|(at, name)| used(*at, name));
    apply(&*store, batch(used_right));
    apply(&*store, batch(wrong));

    let changed = says(&*store, START + 2 * HOUR);
    for topic in [Topic::Limits, Topic::Accounts, Topic::Usage] {
        assert!(changed.topics.contains(&topic), "{topic:?}");
    }
    assert_eq!(changed.revision, ok(store.revision()));
    // Heard before the clock was asked, and taken in after.
    let since = [mine(START + HOUR, 97).into(), link(START + HOUR, 0).into()];
    apply(&*store, batch(since));
    assert_eq!(says(&*store, START + 2 * HOUR).topics, []);

    for until in [START + 2 * HOUR, ahead + 3 * HOUR] {
        let latest = ok(store.latest_limits(None, UtcMs(until))).value;
        let (poll, mine): (Vec<_>, Vec<_>) = latest
            .into_iter()
            .partition(|it| it.source == theirs.source);
        assert_eq!(shares(&mine), [Some(0.97)]);
        // Of what another machine says nobody knows when it was said.
        assert_eq!(poll.len(), usize::from(until > ahead));
    }
    // The two of the clock that was ahead, in one minute with the one before them.
    let history = ok(store.limit_history(&mine(0, 0).limit(), UtcMs(0))).value;
    assert_eq!(shares(&history), [Some(0.5), Some(0.97), Some(0.41)]);
    let links = ok(store.account_links()).value;
    // Who was told of by a wrong clock is not known from there on, until somebody is again.
    let accounts: Vec<_> = links.into_iter().map(|link| link.account).collect();
    let expected = [Some(0), Some(1), None, Some(0)].map(|it| it.map(generate::account));
    assert_eq!(accounts, expected);
    let whose = usage(&*store, Filter::default(), &[Dim::Account]);
    let whose: Vec<_> = whose.into_iter().map(|row| (row.0, row.1)).collect();
    let acme = generate::account(0).to_string();
    assert_eq!(whose, [(vec![None], 11), (vec![Some(acme)], 33)]);

    // What was said is kept as it was said.
    let (records, _) = ok(store.records_after(Cursor::default(), usize::MAX));
    let said = |fact: Fact| records.contains(&Record::Fact(fact));
    assert!(said(mine(ahead, 45).into()) && said(link(ahead + 1, 1).into()));
}

/// No window begins after now. So what is stored is right, and this clock is not.
pub fn a_clock_that_is_behind_changes_nothing(open: Open) {
    let store = open();
    let mine = LimitReading {
        writer: store.id().clone(),
        ..generate::reading(START, 40)
    };
    let link = AccountLink {
        writer: store.id().clone(),
        ..generate::link(START - HOUR, generate::account(0), None)
    };
    apply(&*store, batch([mine.clone().into(), link.clone().into()]));
    let before = ok(store.revision());
    for now in [0, START - 30 * 24 * HOUR, START] {
        let said = says(&*store, now);
        assert_eq!((said.revision, said.topics), (before, vec![]), "{now}");
    }
    assert_eq!(ok(store.account_links()).value, [link]);
    let latest = ok(store.latest_limits(None, FOREVER)).value;
    assert_eq!(latest, [mine]);
}

/// The answers of a session named its account, and then they were kept from whoever
/// listens. It can be on any login since.
pub fn a_session_that_is_unheard_has_no_account(open: Open) {
    let store = open();
    let in_session = |at, percent, unheard| LimitReading {
        account: None,
        unheard,
        source: SourceId::new(if unheard { "usage" } else { "statusline" }),
        session: Some(generate::session(0)),
        ..generate::reading(at, percent)
    };
    let link = |at, account| {
        let account = generate::account(account);
        Fact::from(generate::link(at, account, Some(generate::session(0))))
    };
    let whose = || {
        let latest = ok(store.latest_limits(None, FOREVER)).value;
        let whose = latest.into_iter().map(|it| (it.account, it.linked));
        whose.collect::<Vec<_>>()
    };
    let acme = || (Some(generate::account(0)), true);
    apply(&*store, batch([link(START, 0)]));
    let first = in_session(START + HOUR, 41, false);
    apply(&*store, batch([first.into()]));
    assert_eq!(whose(), [acme()]);
    let later = in_session(START + 4 * HOUR, 43, false);
    apply(&*store, batch([later.into()]));
    assert_eq!(whose(), [acme()]);
    // Taken in late, and before the last one.
    let unheard = in_session(START + 3 * HOUR, 12, true);
    apply(&*store, batch([unheard.into()]));
    assert_eq!(whose(), [acme(), (None, false), (None, false)]);
    // Heard again.
    apply(&*store, batch([link(START + 4 * HOUR, 1)]));
    let globex = (Some(generate::account(1)), true);
    assert_eq!(whose(), [acme(), globex, (None, false)]);
}

/// Years of readings are read a page at a time: pages that follow each other are one read, as
/// a page never ends within a minute, where copies of one reading are.
pub fn a_long_history_comes_in_pages_that_are_one_read(open: Open) {
    const MINUTE: i64 = 60_000;
    let store = open();
    let account = generate::account(0);
    let at = |minute: i64, second: i64| START + minute * MINUTE + second * 1_000;
    let polled = |minute, percent| LimitReading {
        source: SourceId::new("poll"),
        writer: WriterId::new("w2"),
        ..generate::reading(at(minute, 30), percent)
    };
    // Each heard by another machine, so that a copy that is left out shows.
    let in_session = |n, second, percent| LimitReading {
        account: None,
        session: Some(generate::session(n)),
        writer: WriterId::new(["w3", "w4"][usize::from(n)]),
        ..generate::reading(at(2, second), percent)
    };
    let mut undated = generate::reading(at(3, 40), 50);
    undated.undated = true;
    let other = LimitReading {
        window: WindowId::new("day"),
        ..generate::reading(at(1, 10), 70)
    };
    let facts = [
        generate::reading(at(0, 0), 10),
        generate::reading(at(1, 0), 11),
        polled(1, 21),
        other,
        // Three copies of one reading, two of them stored before their account was known.
        in_session(0, 5, 40),
        in_session(1, 30, 41),
        generate::reading(at(2, 50), 42),
        generate::reading(at(3, 0), 13),
        undated,
        polled(4, 24),
        generate::reading(at(6, 59), 16),
    ];
    apply(&*store, batch(facts.map(Fact::from)));
    let links = [0, 1].map(|n| {
        let link = generate::link(START - 900, account.clone(), Some(generate::session(n)));
        Fact::from(link)
    });
    apply(&*store, batch(links));
    let limit = generate::reading(START, 0).limit();
    let whole = ok(store.limit_history(&limit, UtcMs(0))).value;
    assert_eq!(
        shares(&whole),
        [10, 11, 21, 42, 13, 50, 24, 16].map(|it| Some(f64::from(it) / 100.0))
    );
    for most in [1, 2, 3, 4, 100] {
        let paged = super::super::answers::pages(&*store, &limit, UtcMs(0), most);
        assert_eq!(paged, whole, "of {most}");
    }
    // A stretch of whole minutes is what one read has of it, in pages too.
    let stretch = UtcMs(at(1, 0))..UtcMs(at(4, 0));
    let within: Vec<_> = whole
        .iter()
        .filter(|it| stretch.contains(&it.at))
        .cloned()
        .collect();
    assert_eq!(
        ok(store.limit_page(&limit, stretch.clone(), 100))
            .value
            .readings,
        within
    );
    let first = ok(store.limit_page(&limit, stretch.clone(), 1)).value;
    assert_eq!(shares(&first.readings), [Some(0.11), Some(0.21)]);
    assert_eq!(first.more_from, Some(UtcMs(at(2, 0))));
    let rest = ok(store.limit_page(&limit, UtcMs(at(2, 0))..stretch.end, 1)).value;
    assert_eq!(shares(&rest.readings), [Some(0.42)]);
    assert_eq!(rest.more_from, Some(UtcMs(at(3, 0))));
    let last = ok(store.limit_page(&limit, UtcMs(at(3, 0))..stretch.end, 3)).value;
    assert_eq!(shares(&last.readings), [Some(0.13), Some(0.5)]);
    assert_eq!(last.more_from, None);
    let nothing = UtcMs(at(5, 0))..UtcMs(at(6, 0));
    assert_eq!(
        ok(store.limit_page(&limit, nothing, 1)).value,
        Readings::default()
    );
    let unknown = LimitReading {
        window: WindowId::new("hour"),
        ..generate::reading(START, 0)
    };
    let none = ok(store.limit_page(&unknown.limit(), UtcMs(0)..FOREVER, 1)).value;
    assert_eq!(none, Readings::default());
    // All that the limits of an account said comes in pages too, and they are one read as
    // well: the next begins where the minute after a page begins, not with the reading that
    // the copies of that minute make, which is later than some of them (on 2026-12-24 the
    // store that tests count against left those out, and with them who else had heard it).
    let all = UtcMs(0)..FOREVER;
    let whole = ok(store.readings(Some(&account), all.clone(), usize::MAX)).value;
    assert_eq!(whole.more_from, None);
    assert_eq!(whole.readings.len(), 9);
    for most in [1, 2, 3, 4, 100] {
        let (mut paged, mut from) = (Vec::new(), Some(all.start));
        while let Some(start) = from {
            let page = ok(store.readings(Some(&account), start..all.end, most)).value;
            paged.extend(page.readings);
            from = page.more_from;
        }
        assert_eq!(paged, whole.readings, "of {most}");
    }
}
