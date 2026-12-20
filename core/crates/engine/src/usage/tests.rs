use pacer_domain::{Day, Extras, SessionEvent, SessionEventKind, SessionId, UtcMs};
use pacer_ports::testing::FlatRules;
use pacer_ports::{Batch, Store, WriterRole};

use super::*;
use crate::testing::{HOUR, Machine, NOON, agent, request};

const TODAY: Day = Day(20_805);

fn question(by: &[Dim]) -> Question {
    Question {
        days: None,
        grain: Grain::Whole,
        zone: Zone::utc(),
        by: by.to_vec(),
        only: vec![],
    }
}

/// Two projects in four folders, three models, two sessions, three days.
fn machine() -> Machine {
    let mut machine = Machine::new();
    machine
        .disk
        .put("/w/acme", Some("git@git.example:acme/app.git"));
    machine
        .disk
        .put("/w/acme-fix", Some("https://git.example/Acme/app"));
    machine
        .disk
        .put("/w/globex", Some("git@git.example:globex/app.git"));
    let mut requests = vec![
        request("r1", NOON, "model-a", "/w/acme"),
        request("r2", NOON + HOUR, "model-b", "/w/acme-fix"),
        request("r3", NOON - 24 * HOUR, "model-a", "/w/acme"),
        request("r4", NOON - 48 * HOUR, "model-a", "/w/globex"),
        request("r5", NOON, FlatRules::UNPRICED, "/w/globex"),
    ];
    requests[3].session = Some(SessionId::new("s2-long-id"));
    machine.agent_did(&[&requests]);
    machine.catch_up();

    let name = SessionEvent {
        provider: agent(),
        writer: machine.store.id().clone(),
        other_writers: vec![],
        at: UtcMs(NOON),
        session: SessionId::new("s1"),
        event: SessionEventKind::Named,
        name: Some("Fix the build".into()),
        folder: None,
        extras: Extras::default(),
    };
    let mut ledger = machine.store.writer(WriterRole::Command).unwrap();
    let batch = Batch {
        facts: vec![name.into()],
        ..Batch::default()
    };
    ledger.apply(batch, &machine.rules).unwrap();
    drop(ledger);
    machine
}

fn rows(report: &Report) -> Vec<(Vec<&str>, u64)> {
    report
        .rows
        .iter()
        .map(|row| {
            let by = row
                .by
                .iter()
                .map(|name| name.as_ref().map_or("?", Name::shown));
            (by.collect(), row.usage.requests)
        })
        .collect()
}

#[test]
fn days_are_local_and_the_total_is_the_sum_of_the_rows() {
    let machine = machine();
    let mut by_day = question(&[]);
    by_day.grain = Grain::Day;
    by_day.days = Some((Day(TODAY.0 - 1), TODAY));
    let report = usage(&machine.store, &by_day).unwrap();
    let days: Vec<_> = report.rows.iter().map(|row| row.bucket).collect();
    assert_eq!(days, [Bucket::Day(Day(TODAY.0 - 1)), Bucket::Day(TODAY)]);
    assert_eq!(report.total.requests, 4);
    assert_eq!(report.unpriced, [(Some(FlatRules::UNPRICED.to_owned()), 1)]);

    // Twelve and a half hours east, noon UTC is tomorrow.
    by_day.zone = Zone::fixed(750);
    by_day.days = Some((TODAY, TODAY));
    let report = usage(&machine.store, &by_day).unwrap();
    assert_eq!(report.rows.len(), 1);
    assert_eq!(report.total.requests, 1);
}

#[test]
fn the_most_expensive_comes_first() {
    let mut machine = machine();
    machine.rules.nano_per_token_b = 1000;
    machine.catch_up();
    let report = usage(&machine.store, &question(&[Dim::Model])).unwrap();
    let expected = [("model-b", 1), ("model-a", 3), (FlatRules::UNPRICED, 1)];
    assert_eq!(rows(&report), expected.map(|(name, n)| (vec![name], n)));
}

#[test]
fn projects_that_are_one_are_added_up_and_shown_by_name() {
    // The real rules: these know that two addresses are one project.
    let machine = machine();
    let rules = crate::Rules::new(&crate::price_list(None).0);
    let mut ledger = machine.store.writer(WriterRole::Command).unwrap();
    while ledger.rederive(&rules, 1000).unwrap() == pacer_ports::Rederive::More {}
    drop(ledger);

    let report = usage(&machine.store, &question(&[Dim::Project])).unwrap();
    // As the folders that they are in here.
    let expected = [("acme", 3), ("globex", 2)];
    let found = rows(&report);
    assert_eq!(found.len(), 2, "{found:?}");
    for (name, count) in expected {
        let is = |(by, n): &(Vec<&str>, u64)| by[0].eq_ignore_ascii_case(name) && *n == count;
        assert!(found.iter().any(is), "{name}: {found:?}");
    }

    let mut only = question(&[Dim::Model]);
    only.only = vec![(Dim::Project, "acme/".into())];
    let report = usage(&machine.store, &only).unwrap();
    assert_eq!(report.total.requests, 3);
    assert_eq!(report.only[0].1.len(), 1);
}

#[test]
fn a_session_has_its_name_and_can_be_asked_for_by_it() {
    let machine = machine();
    let report = usage(&machine.store, &question(&[Dim::Session])).unwrap();
    assert_eq!(
        rows(&report),
        [(vec!["Fix the build"], 4), (vec!["s2-long-id"], 1)]
    );
    for (word, requests) in [("fix THE", 4), ("s2", 1), ("s1", 4), ("s", 5)] {
        let mut only = question(&[]);
        only.only = vec![(Dim::Session, word.into())];
        let report = usage(&machine.store, &only).unwrap();
        assert_eq!(report.total.requests, requests, "{word}");
    }
}

#[test]
fn a_whole_name_is_meant_before_a_part_of_one() {
    let mut machine = Machine::new();
    machine.agent_did(&[&[
        request("r1", NOON, "model-a", "/w"),
        request("r2", NOON, "model-a-large", "/w"),
        request("r3", NOON, "model-b", "/w"),
    ]]);
    machine.catch_up();
    let ask = |words: &[&str]| {
        let mut only = question(&[]);
        only.only = words
            .iter()
            .map(|word| (Dim::Model, (*word).to_owned()))
            .collect();
        usage(&machine.store, &only).map(|report| report.total.requests)
    };
    assert_eq!(ask(&["Model-A"]), Ok(1));
    assert_eq!(ask(&["model-a-"]), Ok(1));
    assert_eq!(ask(&["MODEL"]), Ok(3));
    assert_eq!(ask(&["model-a", "model-b"]), Ok(2));
    // A wrong word is no empty answer.
    let Err(UsageError::NoSuch { dim, word, known }) = ask(&["modle"]) else {
        panic!("found a model that is not there")
    };
    assert_eq!((dim, word.as_str()), (Dim::Model, "modle"));
    assert_eq!(known, ["model-a", "model-a-large", "model-b"]);
}

#[test]
fn what_is_not_known_is_a_row_of_its_own() {
    let machine = machine();
    let report = usage(&machine.store, &question(&[Dim::Account])).unwrap();
    assert_eq!(rows(&report), [(vec!["?"], 5)]);
    assert_eq!(report.rows[0].by, [None]);
}
