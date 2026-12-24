//! How far back a change reaches, exactly ([`pacer_ports::Reached`]): the daemon's live
//! estimate, its forecasts and what its answers keep are read again from there. Said as
//! "everything" each time a session told its account, that was all of history, many times an
//! hour.

use pacer_domain::{
    AccountId, AccountLink, Evidence, Extras, Fact, LimitReading, ProviderId, Request, SessionId,
    UtcMs, WriterId,
};
use pacer_ports::testing::FlatRules;
use pacer_ports::{Batch, ChangeSet, Reached, Store, Topic, WriterRole};

use super::dice::{self, Dice, START};
use crate::SqliteStore;
use crate::testing::Folder;

const HOUR: i64 = 3_600_000;
const MINUTE: i64 = 60_000;

fn account(name: &str) -> AccountId {
    AccountId::in_realm("anthropic", name)
}

/// Of a session, or with none of the machine's login.
fn link(at: i64, account_name: &str, session: Option<&str>) -> Fact {
    AccountLink {
        provider: ProviderId::new("claude-code"),
        writer: WriterId::new("w1"),
        at: UtcMs(at),
        account: Some(account(account_name)),
        session: session.map(SessionId::new),
        login: None,
        evidence: Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    }
    .into()
}

fn apply(store: &SqliteStore, facts: impl IntoIterator<Item = Fact>) -> ChangeSet {
    let batch = Batch {
        facts: facts.into_iter().collect(),
        ..Batch::default()
    };
    let mut ledger = store.writer(WriterRole::Command).unwrap();
    ledger.apply(batch, &FlatRules::default()).unwrap()
}

fn request(id: &str, at: i64, session: &str) -> Fact {
    Request {
        session: Some(SessionId::new(session)),
        ..dice::request_named(UtcMs(at), id.to_owned())
    }
    .into()
}

/// A session says its account when it starts, and nearly always it is its login's: the link
/// is stored, and neither a request nor a reading is another account's with it.
#[test]
fn a_link_that_moves_nothing_reaches_nowhere() {
    let folder = Folder::new();
    let store = SqliteStore::open(folder.path()).unwrap();
    apply(&store, [link(START, "acme", None)]);
    apply(
        &store,
        [
            request("r1", START + HOUR, "s1"),
            request("r2", START + 2 * HOUR, "s1"),
        ],
    );
    let reading = LimitReading {
        session: Some(SessionId::new("s1")),
        at: UtcMs(START + 2 * HOUR),
        account: Some(account("acme")),
        ..Dice::new(vec![]).reading()
    };
    apply(&store, [reading.into()]);

    let linked = apply(&store, [link(START + 3 * HOUR, "acme", Some("s1"))]);
    assert_eq!(linked.added, 1);
    assert!(linked.topics.contains(&Topic::Accounts));
    assert_eq!(linked.reach, Reached::default());
}

/// One that tells another account than was known reaches back to the first request that is
/// that account's now, and no further.
#[test]
fn a_link_reaches_back_to_the_first_request_it_moves() {
    let folder = Folder::new();
    let store = SqliteStore::open(folder.path()).unwrap();
    apply(&store, [link(START, "acme", None)]);
    // What the session did over an hour before it was heard goes by the login of that time.
    apply(&store, [request("r0", START + HOUR, "s1")]);
    let (first, second) = (
        START + 3 * HOUR + 10 * MINUTE,
        START + 3 * HOUR + 40 * MINUTE,
    );
    apply(
        &store,
        [request("r1", first, "s1"), request("r2", second, "s1")],
    );

    let linked = apply(&store, [link(START + 4 * HOUR, "globex", Some("s1"))]);
    assert_eq!(linked.reach.moved, Some(UtcMs(first)));
    assert_eq!(linked.reach.stored, None);
}

/// A session that is taken up again writes its old turns once more beside the new one: what
/// was stored reaches back to the new one only.
#[test]
fn what_is_read_again_and_found_as_it_was_reaches_nowhere() {
    let folder = Folder::new();
    let store = SqliteStore::open(folder.path()).unwrap();
    apply(&store, [request("r1", START, "s1")]);
    let again = apply(
        &store,
        [
            request("r1", START, "s1"),
            request("r2", START + 9 * HOUR, "s1"),
        ],
    );
    assert_eq!((again.added, again.unchanged), (1, 1));
    assert_eq!(again.reach.stored, Some(UtcMs(START + 9 * HOUR)));
    assert_eq!(
        apply(&store, [request("r1", START, "s1")]).reach,
        Reached::default()
    );
}
