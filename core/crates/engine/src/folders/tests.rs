use std::sync::Arc;

use pacer_domain::{Extras, Fact, SessionEvent, SessionEventKind, SessionId, SourceId, WriterId};
use pacer_ports::testing::ListSource;
use pacer_ports::{Provider, Store, Views, WriterRole};

use super::*;
use crate::Work;
use crate::testing::{self, Machine, NOON, request};

const APP: &str = "git@git.example:acme/app.git";

/// How many looks are stored for a folder.
fn stored(machine: &Machine, folder: &str) -> usize {
    let folders = machine.store.folders().unwrap().value;
    let found = folders.iter().find(|known| known.folder == folder);
    found.map_or(0, |known| known.looks.len())
}

#[test]
fn a_folder_is_looked_at_once_a_day_while_it_is_there_and_once_when_it_is_gone() {
    let mut machine = Machine::new();
    machine.disk.put("/w/acme", Some(APP));
    machine.agent_did(&[&[
        request("r1", NOON, "model-a", "/w/acme"),
        request("r2", NOON, "model-a", "/w/gone"),
    ]]);
    let fresh = machine.catch_up();
    assert_eq!((fresh.folders_left, fresh.news.looked), (0, 2));
    assert_eq!(machine.disk.looked_at(), ["/w/acme", "/w/gone"]);
    assert_eq!(stored(&machine, "/w/acme"), 1);
    assert_eq!(stored(&machine, "/w/gone"), 1);

    machine.later(23 * HOUR);
    machine.catch_up();
    assert_eq!(machine.disk.looked_at(), [""; 0]);

    // A day later, and found as it was: nothing to store, no news of its project, and nothing
    // to do until another day has passed.
    machine.later(HOUR);
    assert_eq!(machine.catch_up().news.looked, 0);
    assert_eq!(machine.disk.looked_at(), ["/w/acme"]);
    assert_eq!(stored(&machine, "/w/acme"), 1);
    machine.catch_up();
    assert_eq!(machine.disk.looked_at(), [""; 0]);

    // Its repository got another address.
    machine
        .disk
        .put("/w/acme", Some("git@git.example:acme/web.git"));
    machine.later(24 * HOUR);
    assert_eq!(machine.catch_up().news.looked, 1);
    assert_eq!(machine.disk.looked_at(), ["/w/acme"]);
    assert_eq!(stored(&machine, "/w/acme"), 2);
}

/// An import stores work past the engine, so nothing names its folders.
#[test]
fn folders_of_work_that_was_stored_by_another_are_looked_at_when_that_one_says_so() {
    let mut machine = Machine::new();
    machine.disk.put("/w/acme", Some(APP));
    machine.disk.put("/w/old", Some(APP));
    machine.agent_did(&[&[request("r1", NOON, "model-a", "/w/acme")]]);
    machine.catch_up();
    assert_eq!(machine.disk.looked_at(), ["/w/acme"]);

    let engine = machine.engine();
    let mut ledger = machine.store.writer(WriterRole::Command).unwrap();
    let mut old = request("r2", NOON, "model-a", "/w/old");
    old.writer = machine.store.id().clone();
    let batch = Batch {
        facts: vec![old.into()],
        ..Batch::default()
    };
    ledger.apply(batch, engine.rules).unwrap();
    engine.look_soon(ledger.as_mut()).unwrap();
    drop(ledger);
    assert_eq!(machine.catch_up().folders_left, 0);
    assert_eq!(machine.disk.looked_at(), ["/w/old"]);
    machine.catch_up();
    assert_eq!(machine.disk.looked_at(), [""; 0]);
}

#[test]
fn a_folder_that_came_back_is_looked_at_when_somebody_works_in_it() {
    let mut machine = Machine::new();
    let one = request("r1", NOON, "model-a", "/w/acme");
    machine.agent_did(&[std::slice::from_ref(&one)]);
    machine.catch_up();
    machine.disk.put("/w/acme", Some(APP));
    machine.later(48 * HOUR);
    machine.disk.looked_at();
    machine.catch_up();
    assert_eq!(machine.disk.looked_at(), [""; 0]);

    let two = request("r2", NOON + 48 * HOUR, "model-a", "/w/acme");
    machine.agent_did(&[&[one], &[two]]);
    machine.catch_up();
    assert_eq!(machine.disk.looked_at(), ["/w/acme"]);
    assert_eq!(stored(&machine, "/w/acme"), 2);
}

#[test]
fn nothing_is_stored_about_a_folder_that_cannot_be_looked_at() {
    let mut machine = Machine::new();
    *machine.disk.unreachable.lock().unwrap() = Some("/far/acme".into());
    machine.agent_did(&[&[request("r1", NOON, "model-a", "/far/acme")]]);
    assert_eq!(machine.catch_up().folders_left, 0);
    assert_eq!(machine.disk.looked_at(), ["/far/acme"]);
    assert_eq!(stored(&machine, "/far/acme"), 0);

    // It may take seconds each time, so not with every command.
    machine.later(HOUR - 1);
    machine.catch_up();
    assert_eq!(machine.disk.looked_at(), [""; 0]);

    *machine.disk.unreachable.lock().unwrap() = None;
    machine.disk.put("/far/acme", Some(APP));
    machine.later(1);
    machine.catch_up();
    assert_eq!(stored(&machine, "/far/acme"), 1);
}

/// A project that a request names by its folder is named by its path until a look says more,
/// and the kept answers of the projects were made without it: a folder that is looked at the
/// first time is news, also where nothing came of it (a disk that is away, a folder that
/// nobody may read), and only the first time.
#[test]
fn a_folder_that_is_looked_at_the_first_time_is_news_whatever_the_look_found() {
    let mut machine = Machine::new();
    *machine.disk.unreachable.lock().unwrap() = Some("/far/acme".into());
    machine.agent_did(&[&[request("r1", NOON, "model-a", "/far/acme")]]);
    let first = machine.catch_up();
    assert_eq!(machine.disk.looked_at(), ["/far/acme"]);
    assert_eq!(stored(&machine, "/far/acme"), 0);
    assert_eq!(first.news.looked, 1);

    // Tried again, and as nothing as before: no news.
    machine.later(HOUR + 1);
    assert_eq!(machine.catch_up().news.looked, 0);
    assert_eq!(machine.disk.looked_at(), ["/far/acme"]);
}

#[test]
fn what_does_not_fit_into_the_time_is_done_the_next_time() {
    let mut machine = Machine::new();
    machine.disk.slow = Some((Arc::clone(&machine.clock), Duration::from_millis(10)));
    let folders = |range: std::ops::Range<i64>| -> Vec<_> {
        range
            .map(|n| request(&format!("r{n}"), NOON + n, "model-a", &format!("/w/{n:04}")))
            .collect()
    };
    machine.agent_did(&[&folders(0..1200)]);
    let some = |machine: &Machine, looking| {
        let work = crate::Work {
            looking: Duration::from_millis(looking),
            ..machine.work()
        };
        machine.engine().catch_up(&work, &mut |_| {}).folders_left
    };
    let left = some(&machine, 100);
    assert!((1150..1200).contains(&left), "{left}");
    // The ones used last came first.
    let looked = machine.disk.looked_at();
    assert_eq!(looked.last().unwrap(), "/w/1199");
    assert_eq!(looked.len(), 1200 - left);

    assert_eq!(some(&machine, 0), left);
    assert_eq!(some(&machine, 1_000_000), 0);
    assert_eq!(machine.disk.looked_at().len(), left);
    assert_eq!(some(&machine, 1_000_000), 0);
    assert_eq!(machine.disk.looked_at(), [""; 0]);
}

#[test]
fn folders_of_another_machine_are_its_own_business() {
    let machine = Machine::new();
    let mut theirs = request("r1", NOON, "model-a", "/w/acme");
    theirs.writer = WriterId::new("another");
    let mut ledger = machine.store.writer(WriterRole::Command).unwrap();
    let batch = Batch {
        facts: vec![theirs.into()],
        ..Batch::default()
    };
    ledger.apply(batch, &machine.rules).unwrap();
    drop(ledger);
    assert_eq!(machine.catch_up().folders_left, 0);
    assert_eq!(machine.disk.looked_at(), [""; 0]);
}

#[test]
fn git_not_answering_is_no_news() {
    let disk = testing::Disk::default();
    disk.put("/w/acme", Some(APP));
    let look = |at| {
        let writer = WriterId::new("w1");
        pacer_ports::Folders::look(&disk, &testing::agent(), &writer, UtcMs(at), "/w/acme").unwrap()
    };
    let (first, mut later) = (look(1), look(2));
    assert!(is_news(None, &first));
    assert!(!is_news(Some(&first), &later));
    later.repository.as_mut().unwrap().first_commits.clear();
    assert!(!is_news(Some(&first), &later));
    // But knowing them at last is.
    assert!(is_news(Some(&later), &first));

    // The same of when it was made; and of another repository, that is news.
    let made = |at| {
        let mut look = look(3);
        look.repository.as_mut().unwrap().made = at;
        look
    };
    assert!(!is_news(Some(&made(Some(UtcMs(1)))), &made(None)));
    assert!(is_news(Some(&made(None)), &made(Some(UtcMs(1)))));
    assert!(is_news(Some(&made(Some(UtcMs(1)))), &made(Some(UtcMs(2)))));
}

/// A folder is cleared, another repository put in it, and a session begins there, all
/// between two daily looks.
#[test]
fn a_folder_is_looked_at_again_when_a_session_begins_in_it() {
    let machine = Machine::new();
    let works = |id: &str, session: &str, folder: &str| -> Fact {
        let mut request = request(id, NOON, "model-a", folder);
        request.writer = machine.store.id().clone();
        request.session = Some(SessionId::new(session));
        request.into()
    };
    let begins = SessionEvent {
        provider: testing::agent(),
        writer: machine.store.id().clone(),
        other_writers: vec![],
        at: UtcMs(NOON),
        session: SessionId::new("s2"),
        event: SessionEventKind::Started,
        name: None,
        folder: Some("/w/acme".into()),
        extras: Extras::default(),
    };
    let steps = [
        vec![works("r1", "s1", "/w/acme"), works("r2", "s1", "/w/lib")],
        vec![works("r3", "s1", "/w/acme")],
        vec![begins.into(), works("r4", "s2", "/w/lib")],
        vec![works("r5", "s2", "/w/acme")],
    ];
    let batch = |facts: &Vec<Fact>| Batch {
        facts: facts.clone(),
        ..Batch::default()
    };
    machine.disk.put("/w/acme", Some(APP));
    machine.disk.put("/w/lib", Some(APP));
    // One that stays, and remembers where it has looked.
    let engine = machine.engine();
    let after = |done: usize| {
        let agents = [Provider {
            sources: vec![Arc::new(ListSource {
                id: SourceId::new("log"),
                batches: steps[..done].iter().map(batch).collect(),
            })],
            id: testing::agent(),
            name: "Agent A".into(),
            pushed: vec![],
        }];
        machine.later(HOUR);
        let work = Work {
            agents: &agents,
            ..machine.work()
        };
        engine.catch_up(&work, &mut |_| {});
        machine.disk.looked_at()
    };
    assert_eq!(after(1), ["/w/acme", "/w/lib"]);
    assert_eq!(after(2), [""; 0]);
    machine
        .disk
        .put("/w/acme", Some("git@git.example:globex/web.git"));
    // Where it begins, and where else it works at once.
    assert_eq!(after(3), ["/w/acme", "/w/lib"]);
    assert_eq!(stored(&machine, "/w/acme"), 2);
    assert_eq!(stored(&machine, "/w/lib"), 1);
    assert_eq!(after(4), [""; 0]);
}
