use std::collections::BTreeMap;

use pacer_domain::{Fact, LimitReading, LimitScope, Request, SessionId, WriterId};
use pacer_ports::testing::{FlatRules, MemoryStore};
use pacer_ports::{Batch, WriterRole};
use serde_json::{Value, json};

use super::*;
use crate::testing::{self, link, names, reading};

/// 2026-03-07 12:00 UTC, a Saturday.
const NOW: i64 = 1_772_884_800_000;
const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;

/// What `facts` are answered with, where a request costs a dollar.
fn ask<T>(facts: Vec<Fact>, switcher: &Switcher, question: impl Fn(&Answers) -> T) -> T {
    let store = MemoryStore::with_id(WriterId::new("w1"));
    let rules = FlatRules {
        nano_per_token: 200_000_000,
        ..FlatRules::default()
    };
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    ledger.apply(batch, &rules).unwrap();
    question(&Answers {
        store: &store,
        names: &names(),
        keep: &Keep::default(),
        zone: &Zone::utc(),
        now: UtcMs(NOW),
        lag: None,
        online: &LimitsOnline::default(),
        said_again: &[],
        version: "0",
        switcher: &|| switcher.clone(),
    })
}

fn json(answer: &impl serde::Serialize) -> Value {
    serde_json::to_value(answer).unwrap()
}

/// Each was worked with in a session of its own, `umbrella` last.
fn four_accounts() -> Vec<Fact> {
    let all = ["globex", "acme", "initech", "umbrella"];
    let links = (1..).zip(all);
    links
        .flat_map(|(nth, name)| {
            let at = NOW - DAY + nth * 1000;
            [
                link(name, name, at),
                reading(name, at, 10 * nth as u32, NOW + DAY),
            ]
        })
        .collect()
}

#[test]
fn accounts_are_listed_by_their_numbers_wherever_they_are() {
    let order = |switcher: &Switcher| {
        ask(four_accounts(), switcher, |answers| {
            let accounts = answers.accounts().unwrap();
            let listed: Vec<_> = accounts.accounts.into_iter().map(|it| it.id).collect();
            let limits = answers.all_limits().unwrap().accounts;
            let limits: Vec<_> = limits.into_iter().filter_map(|it| it.account).collect();
            let cycles = json(&answers.limit_cycles(None).unwrap());
            assert_eq!(cycles["cycles"], json!([]));
            assert_eq!(listed, limits);
            (listed, accounts.parallelism)
        })
    };
    let numbers = |all: &[(&str, u64)]| -> BTreeMap<AccountId, u64> {
        let all = all.iter();
        all.map(|(name, number)| (AccountId::new(format!("maker/{name}")), *number))
            .collect()
    };
    // Who is signed in, and then by id.
    let (listed, parallelism) = order(&Switcher::default());
    assert_eq!(listed, ["umbrella", "acme", "globex", "initech"]);
    assert_eq!(parallelism, "sequential");
    let some = Switcher {
        numbers: numbers(&[("initech", 1), ("globex", 10), ("gone", 2)]),
        has_sessions_apart: false,
    };
    let (listed, parallelism) = order(&some);
    assert_eq!(listed, ["initech", "globex", "umbrella", "acme"]);
    assert_eq!(parallelism, "sequential");
    let all = Switcher {
        numbers: numbers(&[("umbrella", 4), ("initech", 3), ("acme", 2), ("globex", 1)]),
        has_sessions_apart: true,
    };
    let (listed, parallelism) = order(&all);
    assert_eq!(listed, ["globex", "acme", "initech", "umbrella"]);
    assert_eq!(parallelism, "concurrent");
}

/// Somebody with one account works on no several at once, whatever folders there are.
#[test]
fn one_account_is_single() {
    let switcher = Switcher {
        has_sessions_apart: true,
        ..Switcher::default()
    };
    let facts = vec![link("s1", "acme", NOW - DAY)];
    let accounts = ask(facts, &switcher, |answers| answers.accounts().unwrap());
    assert_eq!(accounts.parallelism, "single");
}

#[test]
fn a_cycle_counts_once_it_is_over_with_its_highest_level() {
    const WEEK: i64 = 7 * DAY;
    let open = NOW + DAY;
    let of_week = |account, ago: i64, percent| {
        let ends = open - ago * WEEK;
        reading(account, ends - HOUR, percent, ends)
    };
    let of_model = |ago: i64, percent, number: bool| {
        let Fact::Limit(whole) = of_week("acme", ago, percent) else {
            unreachable!()
        };
        // Its provider named it at first, and only numbers it since.
        let scope_of = if number { "264d05" } else { "Saga" };
        Fact::from(LimitReading {
            scope: LimitScope::Model,
            scope_of: Some(scope_of.into()),
            scope_is_number: number,
            label: Some("Saga".into()),
            ..whole
        })
    };
    let facts = vec![
        link("s1", "acme", NOW - 90 * DAY),
        link("s2", "globex", NOW - 91 * DAY),
        // Open, and so nothing yet.
        of_week("acme", 0, 99),
        of_week("acme", 1, 90),
        // Full, and then somebody who had not heard of it says less.
        reading(
            "acme",
            open - 2 * WEEK - 2 * HOUR,
            100,
            open - 2 * WEEK + 400,
        ),
        of_week("acme", 2, 97),
        of_week("acme", 3, 89),
        of_week("globex", 1, 101),
        of_model(0, 5, true),
        of_model(1, 12, true),
        of_model(2, 91, false),
    ];
    let of = |account: Option<&str>| {
        let whose = account.map(|id| Whose::Account(AccountId::new(id)));
        let ask = |answers: &Answers| json(&answers.limit_cycles(whose.as_ref()).unwrap());
        ask_for(&facts, ask)
    };
    fn ask_for(facts: &[Fact], question: impl Fn(&Answers) -> Value) -> Value {
        ask(facts.to_vec(), &Switcher::default(), question)["cycles"].clone()
    }
    let row = |account: &str, window: &str, counts: [u64; 3]| {
        let [finished, over90, full] = counts;
        json!({ "account": account, "window": window, "finished": finished,
            "over90": over90, "full": full })
    };
    let globex = row("globex", "week", [1, 1, 1]);
    let acme = [
        row("acme", "week", [3, 2, 1]),
        row("acme", "week|264d05|", [2, 1, 0]),
    ];
    assert_eq!(of(Some("maker/globex")), json!([globex]));
    assert_eq!(of(Some("maker/acme")), json!(acme));
    // As in `/v1/accounts`.
    let accounts = ask(facts.clone(), &Switcher::default(), |answers| {
        json(&answers.accounts().unwrap())
    });
    let listed = accounts["accounts"].as_array().unwrap().iter();
    assert_eq!(
        listed.map(|it| &it["id"]).collect::<Vec<_>>(),
        ["globex", "acme"]
    );
    let all = [&[globex][..], &acme[..]].concat();
    assert_eq!(of(None), json!(all));
}

/// Dollars spent at an hour, so many days ago.
fn spent(session: &str, days_ago: i64, hour: i64, dollars: usize) -> Vec<Fact> {
    let at = NOW - 12 * HOUR - days_ago * DAY + hour * HOUR;
    let one = |nth| {
        let id = format!("{session}-{days_ago}-{hour}-{nth}");
        let request = testing::request(&WriterId::new("w1"), &id, at + nth as i64, None);
        let session = Some(SessionId::new(session));
        Fact::from(Request { session, ..request })
    };
    (0..dollars).map(one).collect()
}

/// The rules themselves are tried in [`super::compared`].
#[test]
fn today_and_yesterday_are_beside_ones_own_days() {
    let mut facts = vec![
        link("s1", "acme", NOW - 90 * DAY),
        link("s2", "globex", NOW - 91 * DAY),
    ];
    // Five weekends before this Saturday, with 2 dollars by noon on Saturdays and 4 on Sundays.
    for week in 1..=5 {
        facts.extend(spent("s1", 7 * week, 9, 1));
        facts.extend(spent("s1", 7 * week, 12, 1));
        facts.extend(spent("s1", 7 * week, 13, 30));
        facts.extend(spent("s1", 7 * week - 1, 8, 4));
    }
    facts.extend(spent("s1", 0, 11, 6));
    facts.extend(spent("s1", 1, 23, 5));
    facts.extend(spent("s2", 1, 1, 60));
    let of = |account: Option<&str>| {
        let whose = account.map(|id| Whose::Account(AccountId::new(id)));
        let question = |answers: &Answers| json(&answers.compared(whose.as_ref()).unwrap());
        let mut answer = ask(facts.clone(), &Switcher::default(), question);
        assert_eq!(answer["generatedAt"], "2026-03-07T12:00:00Z");
        (answer["today"].take(), answer["yesterday"].take())
    };
    // Five days with 2 and five with 4, of which 3 is the middle.
    let today = json!({ "date": "2026-03-07", "costUsd": 6.0, "usualByNowUsd": 3.0,
        "ratio": 2.0, "days": 10 });
    // Five Saturdays cost 32, and everything else less, since the one 35 days ago.
    let yesterday = |cost: f64, rank: u64| json!({ "date": "2026-03-06", "costUsd": cost, "rank": rank, "of": 35 });
    assert_eq!(of(Some("maker/acme")), (today.clone(), yesterday(5.0, 6)));
    assert_eq!(of(None), (today, yesterday(65.0, 1)));
    // One day is no history.
    assert_eq!(of(Some("maker/globex")), (Value::Null, Value::Null));
}
