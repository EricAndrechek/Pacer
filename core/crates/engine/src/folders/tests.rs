use std::sync::Arc;

use pacer_domain::WriterId;
use pacer_ports::{Store, Views, WriterRole};

use super::*;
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
    assert_eq!(machine.catch_up().folders_left, 0);
    assert_eq!(machine.disk.looked_at(), ["/w/acme", "/w/gone"]);
    assert_eq!(stored(&machine, "/w/acme"), 1);
    assert_eq!(stored(&machine, "/w/gone"), 1);

    machine.later(23 * HOUR);
    machine.catch_up();
    assert_eq!(machine.disk.looked_at(), [""; 0]);

    // A day later, and found as it was: nothing to store, and nothing to do until
    // another day has passed.
    machine.later(HOUR);
    machine.catch_up();
    assert_eq!(machine.disk.looked_at(), ["/w/acme"]);
    assert_eq!(stored(&machine, "/w/acme"), 1);
    machine.catch_up();
    assert_eq!(machine.disk.looked_at(), [""; 0]);

    // Its repository got another address.
    machine
        .disk
        .put("/w/acme", Some("git@git.example:acme/web.git"));
    machine.later(24 * HOUR);
    machine.catch_up();
    assert_eq!(machine.disk.looked_at(), ["/w/acme"]);
    assert_eq!(stored(&machine, "/w/acme"), 2);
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
}
