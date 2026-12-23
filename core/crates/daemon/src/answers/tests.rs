use std::collections::BTreeMap;

use pacer_domain::{Fact, LimitReading, LimitScope, Request, SessionId, SourceId, WriterId};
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

/// What one usage answer of the provider's own endpoint says, `beside` its first reading.
fn asked(account: &str, at: i64, beside: Value) -> Fact {
    let Fact::Limit(reading) = reading(account, at, 30, NOW + DAY) else {
        unreachable!()
    };
    Fact::from(LimitReading {
        source: SourceId::new("usage-endpoint"),
        extras: serde_json::from_value(beside).unwrap(),
        ..reading
    })
}

/// The accounts' fields `names`, by the account.
fn of_accounts(facts: Vec<Fact>, names: &[&str]) -> BTreeMap<String, Vec<Value>> {
    let accounts = ask(facts, &Switcher::default(), |answers| {
        json(&answers.accounts().unwrap())
    });
    let accounts = accounts["accounts"].as_array().unwrap().iter();
    let fields = |it: &Value| names.iter().map(|name| it[name].clone()).collect();
    let by = accounts.map(|it| (it["id"].as_str().unwrap().to_owned(), fields(it)));
    by.collect()
}

#[test]
fn what_was_spent_beyond_the_plan_is_what_the_newest_answer_of_this_month_says() {
    let on = |credits: f64| {
        json!({ "agent-a.extra_usage": { "is_enabled": true, "monthly_limit": 5000,
            "used_credits": credits, "utilization": credits / 50.0 } })
    };
    let all = ["acme", "globex", "initech", "umbrella", "hooli"];
    let mut facts: Vec<_> = all.iter().map(|it| link(it, it, NOW - DAY)).collect();
    facts.extend([
        // Of credits worth a cent: $50 a month, of which $1.20 and then $3.45 were spent.
        asked("acme", NOW - 2 * HOUR, on(120.0)),
        asked("acme", NOW - HOUR, on(345.0)),
        // Turned off since.
        asked("globex", NOW - 2 * HOUR, on(120.0)),
        asked(
            "globex",
            NOW - HOUR,
            json!({ "agent-a.extra_usage": { "is_enabled": false, "used_credits": 120.0 } }),
        ),
        // As the app before this core kept it.
        asked(
            "initech",
            NOW - HOUR,
            json!({ "mac-store.extra_usage_cents": 250 }),
        ),
        // On the 28th of February, which is paid for.
        asked("umbrella", NOW - 7 * DAY, on(900.0)),
        // The newest says nothing of it.
        asked("hooli", NOW - 2 * HOUR, on(100.0)),
        asked("hooli", NOW - HOUR, json!({})),
    ]);
    let told = of_accounts(facts, &["overageUsd", "overageAt"]);
    let at = json!("2026-03-07T11:00:00Z");
    let none = vec![Value::Null, Value::Null];
    assert_eq!(told["acme"], [json!(3.45), at.clone()]);
    assert_eq!(told["initech"], [json!(2.5), at]);
    for account in ["globex", "umbrella", "hooli"] {
        assert_eq!(told[account], none, "{account}");
    }
}

#[test]
fn the_programs_on_an_account_are_those_of_the_last_half_hour() {
    let minutes = |n: i64| NOW - n * 60 * 1000;
    let used = |id: &str, session: &str, at: i64| -> Fact {
        let request = testing::request(&WriterId::new("w1"), id, at, None);
        let session = Some(SessionId::new(session));
        Request { session, ..request }.into()
    };
    // Desktop signs in by itself, and says so in the record of each session.
    let desktop = json!({ "provider": "agent-a", "writer": "w1", "at": NOW - DAY,
        "account": "maker/acme", "session": "d1", "evidence": "session_record" });
    let facts = vec![
        link("s1", "acme", NOW - DAY),
        Fact::Account(serde_json::from_value(desktop).unwrap()),
        link("s2", "globex", NOW - DAY),
        link("s3", "initech", NOW - DAY),
        used("r1", "s1", minutes(20)),
        used("r2", "s1", minutes(12)),
        used("r3", "d1", minutes(3)),
        used("r4", "s2", minutes(31)),
        used("r5", "s3", minutes(30)),
    ];
    let told = of_accounts(facts, &["clients"]);
    let client = |app: &str, at: &str| json!({ "app": app, "lastAt": at });
    let acme = [
        client("claude-desktop", "2026-03-07T11:57:00Z"),
        client("claude-code", "2026-03-07T11:48:00Z"),
    ];
    assert_eq!(told["acme"], [json!(acme)]);
    assert_eq!(told["globex"], [json!([])]);
    assert_eq!(
        told["initech"],
        [json!([client("claude-code", "2026-03-07T11:30:00Z")])]
    );
}

/// The rule itself is tried in [`pacer_domain::early`].
#[test]
fn a_window_reset_early_says_when_it_was_first_read_low() {
    let minutes = |n: i64| NOW - n * 60 * 1000;
    let week = |account, at, percent| reading(account, at, percent, NOW + DAY);
    let facts = vec![
        link("s1", "acme", NOW - 90 * DAY),
        link("s2", "globex", NOW - 90 * DAY),
        week("acme", minutes(60), 40),
        week("acme", minutes(20), 2),
        week("acme", minutes(15), 3),
        // Once is no reset: it may have been one wrong answer.
        week("globex", minutes(60), 40),
        week("globex", minutes(2), 1),
    ];
    let early = |now: i64| {
        let facts = facts.clone();
        let question = |answers: &Answers| {
            let answers = Answers {
                now: UtcMs(now),
                ..*answers
            };
            let all = json(&answers.all_limits().unwrap());
            let all = all["accounts"].as_array().unwrap().iter();
            let early = all.map(|it| {
                let window = &it["limits"]["week"];
                (it["account"].clone(), window["resetEarlyAt"].clone())
            });
            early
                .map(|(account, at)| (account.to_string(), at))
                .collect::<BTreeMap<_, _>>()
        };
        ask(facts, &Switcher::default(), question)
    };
    let told = early(NOW);
    assert_eq!(told["\"acme\""], json!("2026-03-07T11:40:00Z"));
    assert_eq!(told["\"globex\""], Value::Null);
    // Before it stayed low long enough.
    assert_eq!(early(minutes(17))["\"acme\""], Value::Null);
}

/// The forecasts that a test sets, given to a [`Keep`] and still the test's.
struct Shared(std::sync::Arc<pacer_ports::testing::SetForecasts>);

impl pacer_ports::Forecasts for Shared {
    fn at_reset(
        &self,
        kind: &pacer_ports::Kind,
        asked: &[usize],
        limits: pacer_ports::Revision,
        zone: &Zone,
        now: UtcMs,
    ) -> Vec<pacer_ports::Outlook> {
        self.0.at_reset(kind, asked, limits, zone, now)
    }

    fn bytes(&self) -> usize {
        0
    }
}

#[test]
fn each_limit_is_forecast_as_its_forecaster_says_it() {
    use pacer_ports::testing::SetForecasts;
    use pacer_ports::{AtReset, Outlook, Unsaid, Views};
    const WEEK: i64 = 7 * DAY;
    let open = NOW + DAY;
    let of_model = |account, at, percent, number: bool| {
        let Fact::Limit(whole) = reading(account, at, percent, open) else {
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
    let Fact::Limit(pool) = reading("acme", NOW - HOUR, 30, open) else {
        unreachable!()
    };
    let pool = LimitReading {
        scope: LimitScope::Pool,
        scope_of: Some("team".into()),
        ..pool
    };
    let facts = vec![
        link("s1", "acme", NOW - 90 * DAY),
        link("s2", "globex", NOW - 91 * DAY),
        link("s3", "initech", NOW - 92 * DAY),
        reading("acme", NOW - WEEK - DAY, 70, open - WEEK),
        reading("acme", NOW - HOUR, 41, open),
        reading("globex", NOW - HOUR, 12, open),
        // Its last week is long over: it has no limit now, and its windows count all the same.
        reading("initech", NOW - 30 * DAY, 90, open - 4 * WEEK),
        of_model("acme", NOW - 2 * DAY, 5, false),
        of_model("acme", NOW - HOUR, 9, true),
        pool.into(),
    ];
    let set = std::sync::Arc::new(SetForecasts::default());
    let keep = Keep::default();
    keep.forecast_with(Box::new(Shared(std::sync::Arc::clone(&set))));
    let said = |percent, range| {
        Outlook::Said(AtReset {
            percent,
            resets: UtcMs(open + 412),
            range,
            rule: "past-recent-pace".into(),
        })
    };
    set.set(
        "agent-a|week",
        Some("maker/acme"),
        said(87.25, Some((80.04, 95.96))),
    );
    set.set("agent-a|week|Saga|", Some("maker/acme"), said(30.0, None));
    let store = MemoryStore::with_id(WriterId::new("w1"));
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    let answers = Answers {
        store: &store,
        names: &names(),
        keep: &keep,
        zone: &Zone::utc(),
        now: UtcMs(NOW),
        lag: None,
        online: &LimitsOnline::default(),
        said_again: &[],
        version: "0",
        switcher: &Switcher::default,
    };
    let of = |whose: Option<Whose>| json(&answers.limit_forecasts(whose.as_ref()).unwrap());
    let all = of(None);
    let resets = "2026-03-08T12:00:00Z";
    let globex = json!({ "account": "globex", "window": "week", "usedPercent": 12.0,
        "resetsAt": resets, "why": "building" });
    let acme = [
        json!({ "account": "acme", "window": "week", "usedPercent": 41.0, "resetsAt": resets,
            "atResetPercent": 87.3, "lowPercent": 80.0, "highPercent": 96.0,
            "rule": "past-recent-pace" }),
        json!({ "account": "acme", "window": "week|Saga|", "usedPercent": 9.0,
            "resetsAt": resets, "atResetPercent": 30.0, "rule": "past-recent-pace" }),
    ];
    assert_eq!(all["schemaVersion"], 1);
    assert_eq!(all["generatedAt"], "2026-03-07T12:00:00Z");
    assert_eq!(all["revision"], store.revision().unwrap().0);
    assert_eq!(all["forecasts"], json!([globex, acme[0], acme[1]]), "{all}");
    let acme_only = of(Some(Whose::Account(AccountId::new("maker/acme"))));
    assert_eq!(acme_only["forecasts"], json!(acme));
    assert_eq!(of(Some(Whose::Nobody))["forecasts"], json!([]));

    // What the forecaster was asked: every account of a kind, those with a limit now asked
    // for, and what a source only numbers with what another names.
    let asked = set.asked();
    let limits = store.revision().unwrap();
    assert!(
        asked
            .iter()
            .all(|it| it.limits == limits && it.now == UtcMs(NOW))
    );
    let week = asked
        .iter()
        .find(|it| it.kind.name == "agent-a|week")
        .unwrap();
    let holders: Vec<_> = week
        .kind
        .accounts
        .iter()
        .map(|it| it.account.clone())
        .collect();
    let account = |name: &str| Some(AccountId::new(format!("maker/{name}")));
    assert_eq!(
        holders,
        [account("acme"), account("globex"), account("initech")]
    );
    assert_eq!(week.asked, [1, 0]);
    let model = asked
        .iter()
        .find(|it| it.kind.name.contains("Saga"))
        .unwrap();
    assert_eq!(model.kind.accounts.len(), 1);
    assert_eq!(model.kind.accounts[0].limits.len(), 2);
    assert!(!asked.iter().any(|it| it.kind.name.contains("team")));

    // Of a window that is over by now, it is still taking in what was read since.
    set.set(
        "agent-a|week",
        Some("maker/acme"),
        Outlook::Said(AtReset {
            resets: UtcMs(open - WEEK),
            ..match said(70.0, None) {
                Outlook::Said(it) => it,
                Outlook::Unsaid(_) => unreachable!(),
            }
        }),
    );
    set.set(
        "agent-a|week",
        Some("maker/globex"),
        Outlook::Unsaid(Unsaid::Early),
    );
    let all = of(None);
    assert_eq!(all["forecasts"][0]["why"], "early");
    assert_eq!(all["forecasts"][1]["why"], "building");
    assert!(all["forecasts"][1].get("atResetPercent").is_none());
}

#[test]
fn without_a_forecaster_nothing_is_said_of_where_limits_end() {
    let facts = vec![
        link("s1", "acme", NOW - DAY),
        reading("acme", NOW - HOUR, 41, NOW + DAY),
    ];
    let all = ask(facts, &Switcher::default(), |answers| {
        json(&answers.limit_forecasts(None).unwrap())
    });
    let row = json!({ "account": "acme", "window": "week", "usedPercent": 41.0,
        "resetsAt": "2026-03-08T12:00:00Z" });
    assert_eq!(all["forecasts"], json!([row]));
}
