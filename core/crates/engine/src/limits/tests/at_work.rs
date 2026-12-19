//! How many sessions work with each login.

use super::*;
use crate::{KnownAccounts, sessions_now};

/// What `session` asked, so many minutes ago.
fn asked(ago: i64, session: &str) -> Fact {
    let id = format!("{session}-{ago}");
    let mut asked = request(&id, NOON - ago * MINUTE, "model-a", "/work/acme");
    asked.session = Some(SessionId::new(session));
    asked.into()
}

/// As somebody heard who asked the server about an account.
fn listed(account: &str, ago: i64) -> Fact {
    let listed = LimitReading {
        session: None,
        source: SourceId::new("poll"),
        refusing: None,
        ..of(account, week(ago, 20.0, ""))
    };
    listed.into()
}

fn sessions(world: &World) -> Vec<(String, usize)> {
    let logins = world.limits().logins.into_iter();
    logins.map(|it| (it.account, it.sessions)).collect()
}

/// #744: without the plugin no session says whose it is. Its requests are the machine's
/// login's all the same.
#[test]
fn a_session_counts_for_the_login_that_its_requests_are_counted_for() {
    let world = World::new([
        moved(300, "acme", None, Evidence::LoginFile),
        listed("acme", 3),
        listed("globex", 3),
        asked(14, "s1"),
        asked(2, "s1"),
        asked(5, "s2"),
        asked(1, "s3"),
        asked(16, "done"),
        asked(200, "long done"),
        moved(200, "globex", Some("apart"), Evidence::Response),
        asked(4, "apart"),
    ]);
    let expected = [("acme".to_owned(), 3), ("globex".to_owned(), 1)];
    assert_eq!(sessions(&world), expected);
    // The same as in the use by account.
    let query = UsageQuery {
        span: Some(SlotSpan {
            from: UtcMs(NOON - 15 * MINUTE).slot(),
            to: Slot(UtcMs(NOON).slot().0 + 1),
        }),
        by: vec![Dim::Account],
        ..UsageQuery::default()
    };
    let used = world.0.store.usage(&query).unwrap().value.into_iter();
    let used: Vec<_> = used.map(|row| (row.by, row.sessions)).collect();
    let name = |name: &str| vec![Some(format!("acme.com/{name}"))];
    assert_eq!(used, [(name("acme"), 3), (name("globex"), 1)]);

    // And as whoever answers for the API goes by: a session's last request, and the login
    // that its next one would be on.
    let store = &world.0.store;
    let known = KnownAccounts::read(store, UtcMs(NOON)).unwrap();
    let now = sessions_now(store, UtcMs(NOON - 15 * MINUTE), 100).unwrap();
    assert_eq!(now.len(), 4);
    for session in now {
        let name = if session.session.as_str() == "apart" {
            "acme.com/globex"
        } else {
            "acme.com/acme"
        };
        let next = known.current_of(&session.session).unwrap();
        assert_eq!(session.account.unwrap().as_str(), name);
        // One that was linked before the machine's login is known to have one of its own.
        assert_eq!(next.account.as_str(), name);
    }
}

/// After a change of the login, each request is of the one that was there when it was made,
/// and a session is where its last one was.
#[test]
fn a_session_that_moved_counts_once() {
    let world = World::new([
        moved(300, "acme", None, Evidence::LoginFile),
        moved(8, "globex", None, Evidence::LoginFile),
        listed("acme", 3),
        listed("globex", 3),
        asked(12, "stopped"),
        asked(12, "goes on"),
        asked(2, "goes on"),
    ]);
    let expected = [("globex".to_owned(), 1), ("acme".to_owned(), 1)];
    assert_eq!(sessions(&world), expected);

    // With the plugin, which tells of an answer before the transcript is read.
    let world = World::new([
        link(300, "acme", Some("s1")),
        of("acme", week(12, 20.0, "s1")).into(),
        asked(12, "s1"),
        link(1, "globex", Some("s1")),
        of("globex", week(1, 5.0, "s1")).into(),
        of("globex", week(1, 5.0, "only heard")).into(),
    ]);
    let expected = [("acme".to_owned(), 0), ("globex".to_owned(), 2)];
    assert_eq!(sessions(&world), expected);
}

/// What it asked is counted for nobody, and it was told limits that are somebody's.
#[test]
fn a_session_of_a_login_without_a_name_counts_for_that() {
    let world = World::new([
        day(2, 40.0, "s1").into(),
        asked(2, "s1"),
        asked(2, "never told of limits"),
    ]);
    assert_eq!(sessions(&world), [(String::new(), 1)]);
}
