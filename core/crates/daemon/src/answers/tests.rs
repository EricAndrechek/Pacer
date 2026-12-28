use std::collections::BTreeMap;

use pacer_domain::{
    Evidence, Fact, LimitReading, LimitScope, Renew, Request, SessionId, SourceId, WriterId,
};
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
    ask_with(facts, switcher, None, question)
}

/// The same, where whoever asks for limits said this of the logins.
fn ask_with<T>(
    facts: Vec<Fact>,
    switcher: &Switcher,
    logins: Option<&[LoginEnd]>,
    question: impl Fn(&Answers) -> T,
) -> T {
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
        logins,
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

#[test]
fn an_account_says_when_its_login_ends_how_it_is_renewed_and_whether_it_is_signed_out() {
    let id = |name: &str| AccountId::new(format!("maker/{name}"));
    let logins = [
        LoginEnd {
            account: id("acme"),
            ends: UtcMs(NOW + 2 * DAY + 1500),
            renew: Renew::Switcher(1),
            signed_out: false,
        },
        LoginEnd {
            account: id("globex"),
            ends: UtcMs(NOW - DAY),
            renew: Renew::Agent,
            signed_out: true,
        },
    ];
    let accounts = ask_with(four_accounts(), &Switcher::default(), Some(&logins), |it| {
        json(&it.accounts().unwrap())
    });
    let all = accounts["accounts"].as_array().unwrap();
    let of = |name: &str| all.iter().find(|it| it["id"] == name).unwrap().clone();
    let acme = of("acme");
    assert_eq!(acme["loginEndsAt"], json!("2026-03-09T12:00:01Z"));
    assert_eq!(acme["renewWith"], json!({"kind": "claude-swap", "slot": 1}));
    assert_eq!(acme["signedOut"], json!(false));
    let globex = of("globex");
    assert_eq!(globex["loginEndsAt"], json!("2026-03-06T12:00:00Z"));
    assert_eq!(globex["renewWith"], json!({"kind": "claude-code"}));
    assert_eq!(globex["signedOut"], json!(true));
    // Nothing of one whose logins are not read.
    let initech = of("initech");
    for field in ["loginEndsAt", "renewWith", "signedOut"] {
        assert!(initech.get(field).is_none(), "{initech}");
    }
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

/// As where a switcher put a login there that no server was asked about yet.
#[test]
fn while_nobody_knows_who_is_logged_in_the_limits_are_of_whoever_is_used_most() {
    let at = |minutes: i64| NOW - minutes * HOUR / 60;
    let nobody = |ago| {
        let Fact::Account(mut link) = link("", "", at(ago)) else {
            unreachable!()
        };
        (link.session, link.account) = (None, None);
        link.evidence = Evidence::LoginFile;
        Fact::from(link)
    };
    // Each session with whose it said that it is, and when, and when it was used last. Nobody is
    // known since `ago`.
    let shown = |ago: i64, sessions: &[(&str, &str, i64, i64)]| {
        let mut facts = vec![
            reading("acme", at(59), 97, NOW + DAY),
            reading("globex", at(58), 20, NOW + DAY),
            nobody(ago),
        ];
        for (session, account, said, used) in sessions {
            let request = testing::request(&WriterId::new("w1"), session, at(*used), None);
            if !account.is_empty() {
                facts.push(link(session, account, at(*said)));
            }
            let session = Some(SessionId::new(*session));
            facts.push(Fact::from(Request { session, ..request }));
        }
        ask(facts, &Switcher::default(), |answers| {
            let accounts = json(&answers.accounts().unwrap());
            assert_eq!(accounts["activeAccountId"], Value::Null);
            let limited = answers.limited(None).unwrap();
            let limited = limited.map(|account| pacer_api::public_id(&account).to_owned());
            let file = json(&answers.widgets().unwrap());
            assert_eq!(file["activeAccountId"], json!(limited));
            limited
        })
    };
    let most = [
        ("1", "acme", 6, 6),
        ("2", "acme", 5, 5),
        ("3", "globex", 1, 1),
    ];
    assert_eq!(shown(7, &most).as_deref(), Some("acme"));
    // Of as many each always the same one, whichever was used last.
    for used in [1, 4] {
        let two = [("1", "acme", 6, 2), ("2", "globex", 6, used)];
        assert_eq!(shown(7, &two).as_deref(), Some("globex"));
    }
    // An account that is full was left a while ago, for one that nobody could name.
    let left = [
        ("1", "acme", 55, 50),
        ("2", "acme", 45, 40),
        ("3", "acme", 30, 20),
        ("4", "globex", 10, 1),
        // They were acme's before, and do not say whose they are now.
        ("5", "acme", 40, 2),
        ("6", "acme", 40, 3),
        ("7", "", 0, 1),
    ];
    assert_eq!(shown(15, &left).as_deref(), Some("globex"));
    assert_eq!(shown(15, &left[..3]), None);
    assert_eq!(shown(15, &left[4..]), None);
    assert_eq!(shown(15, &[]), None);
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
    // Above all of them.
    let today = json!({ "date": "2026-03-07", "costUsd": 6.0, "usualByNowUsd": 3.0,
        "ratio": 2.0, "percentile": 1.0, "days": 10 });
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

#[test]
fn each_limit_is_forecast_as_its_forecaster_says_it() {
    use pacer_ports::testing::SetForecasts;
    use pacer_ports::{AtReset, Compared, Outlook, Unsaid, Views};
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
    keep.forecast_with(Box::new(std::sync::Arc::clone(&set)));
    let said = |percent, range| {
        Outlook::Said(AtReset {
            percent,
            resets: UtcMs(open + 412),
            range,
            rule: "past-recent-pace".into(),
            withheld: None,
            may_hit: false,
            hits_at: None,
            compared: Compared::default(),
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
        logins: None,
    };
    let of = |whose: Option<Whose>| json(&answers.limit_forecasts(whose.as_ref()).unwrap());
    let all = of(None);
    let resets = "2026-03-08T12:00:00Z";
    let globex = json!({ "account": "globex", "window": "week", "usedPercent": 12.0,
        "resetsAt": resets, "why": "building", "mayHit": false });
    let acme = [
        json!({ "account": "acme", "window": "week", "usedPercent": 41.0, "resetsAt": resets,
            "atResetPercent": 87.3, "lowPercent": 80.0, "highPercent": 96.0,
            "rule": "past-recent-pace", "mayHit": false }),
        json!({ "account": "acme", "window": "week|Saga|", "usedPercent": 9.0,
            "resetsAt": resets, "atResetPercent": 30.0, "rule": "past-recent-pace",
            "mayHit": false }),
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
    let holders: Vec<usize> = week.asked.iter().map(|it| it.holder).collect();
    assert_eq!(holders, [1, 0]);
    // As `/v1/limits` has them now.
    let acme_now = &week.asked[1];
    assert_eq!(acme_now.percent, 41.0);
    assert_eq!(acme_now.resets, Some(UtcMs(open)));
    assert_eq!(acme_now.length_ms, WEEK);
    let model = asked
        .iter()
        .find(|it| it.kind.name.contains("Saga"))
        .unwrap();
    assert_eq!(model.kind.accounts.len(), 1);
    assert_eq!(model.kind.accounts[0].limits.len(), 2);
    assert!(!asked.iter().any(|it| it.kind.name.contains("team")));

    // Each why in its word.
    for (why, word) in [
        (Unsaid::Early, "early"),
        (Unsaid::NoReset, "noReset"),
        (Unsaid::Failed, "failed"),
        (Unsaid::NoBetterThanPace, "noBetterThanPace"),
        (Unsaid::Unsure, "unsure"),
    ] {
        set.set("agent-a|week", Some("maker/globex"), Outlook::Unsaid(why));
        let all = of(None);
        assert_eq!(all["forecasts"][0]["why"], word);
        assert!(all["forecasts"][0].get("atResetPercent").is_none());
    }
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
        "resetsAt": "2026-03-08T12:00:00Z", "mayHit": false });
    assert_eq!(all["forecasts"], json!([row]));
}

/// Of one limit, every rule as the forecaster says it: the least missed first, those with no
/// record last, and the one `/v1/limits/forecast` gives marked, with its numbers.
#[test]
fn each_rule_of_a_limit_is_compared_as_its_forecaster_says_it() {
    use pacer_ports::testing::SetForecasts;
    use pacer_ports::{AtReset, Compared, Outlook, RuleSaid, Unsaid};
    let open = NOW + DAY;
    let facts = vec![
        link("s1", "acme", NOW - 90 * DAY),
        link("s2", "globex", NOW - 91 * DAY),
        reading("acme", NOW - HOUR, 41, open),
        reading("globex", NOW - HOUR, 12, open),
    ];
    let store = MemoryStore::with_id(WriterId::new("w1"));
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    let set = std::sync::Arc::new(SetForecasts::default());
    let keep = Keep::default();
    keep.forecast_with(Box::new(std::sync::Arc::clone(&set)));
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
        logins: None,
    };
    let get = |target: &str| crate::reply(&answers, target).unwrap();
    let compared = |target: &str| -> Value {
        let reply = get(target);
        assert_eq!(reply.status, 200, "{target}: {}", reply.body);
        serde_json::from_str(&reply.body).unwrap()
    };
    // In the forecaster's order, as a forecaster says them.
    let rule = |rule: &str, percent, range, typical_miss, beats_pace| RuleSaid {
        rule: rule.into(),
        percent,
        range,
        typical_miss,
        beats_pace,
        kept: rule == "chosen-by-record",
    };
    // And 0.9's curve fits, but for `diurnal-rate`, which had nothing to say: a rule with no
    // answer is not given.
    let rules = |missed: [Option<f64>; 14]| {
        vec![
            rule("stays", 41.0, None, missed[0], false),
            rule("average-pace", 70.0, Some((60.0, 85.0)), missed[1], false),
            rule("last-eight", 80.0, Some((70.0, 92.0)), missed[2], true),
            rule("past-moments", 85.0, Some((78.0, 93.0)), missed[3], true),
            rule(
                "past-recent-pace",
                87.25,
                Some((80.04, 95.96)),
                missed[4],
                true,
            ),
            rule("past-self-scaled", 90.0, None, missed[5], true),
            rule(
                "picked-by-likeness",
                87.25,
                Some((79.0, 96.5)),
                missed[6],
                true,
            ),
            rule(
                "chosen-by-record",
                87.25,
                Some((80.04, 95.96)),
                missed[7],
                true,
            ),
            rule("linear-recent", 96.5, None, missed[8], true),
            rule("recent-rate", 93.0, Some((84.0, 100.0)), missed[9], true),
            rule("recency-weighted", 91.75, None, missed[10], true),
            rule("saturating", 74.0, None, missed[11], true),
            rule("damped-acceleration", 98.0, None, missed[12], true),
            rule("kalman-trend", 89.5, None, missed[13], true),
        ]
    };
    let said = |withheld, rules| {
        Outlook::Said(AtReset {
            percent: 87.25,
            resets: UtcMs(open + 412),
            range: Some((80.04, 95.96)),
            rule: "past-recent-pace".into(),
            withheld,
            may_hit: false,
            hits_at: None,
            compared: Compared {
                own_windows: 6,
                other_windows: 12,
                rules,
            },
        })
    };
    let missed = [
        30.2, 12.0, 9.5, 6.25, 4.12, 7.8, 4.4, 4.0, 8.1, 7.6, 8.4, 9.9, 8.3, 9.0,
    ]
    .map(Some);
    set.set(
        "agent-a|week",
        Some("maker/acme"),
        said(None, rules(missed)),
    );
    let target = "/v1/limits/forecast/compare?account=acme&window=week";
    let answer = compared(target);
    // As it is sent, word for word.
    let recorded = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../testdata/api/limits-forecast-compare.json"
    );
    if std::env::var("PACER_API_VECTORS").as_deref() == Ok("write") {
        std::fs::write(recorded, get(target).body).unwrap();
    }
    assert_eq!(get(target).body, std::fs::read_to_string(recorded).unwrap());
    let order: Vec<&str> = answer["rules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|it| it["rule"].as_str().unwrap())
        .collect();
    let best_first = [
        "chosen-by-record",
        "past-recent-pace",
        "picked-by-likeness",
        "past-moments",
        "recent-rate",
        "past-self-scaled",
        "linear-recent",
        "damped-acceleration",
        "recency-weighted",
        "kalman-trend",
        "last-eight",
        "saturating",
        "average-pace",
        "stays",
    ];
    assert_eq!(order, best_first);
    // The one shown is what the forecast gives, to the tenth: 87.25 is 87.3.
    let forecast = compared("/v1/limits/forecast");
    let given = forecast["forecasts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|it| it["account"] == "acme")
        .unwrap()
        .clone();
    let shown: Vec<&Value> = answer["rules"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|it| it["shown"] == true)
        .collect();
    assert_eq!(shown.len(), 1, "{answer}");
    for field in ["atResetPercent", "lowPercent", "highPercent"] {
        assert_eq!(shown[0][field], given[field], "{field}");
    }
    assert_eq!(answer["chosen"], given["rule"]);
    assert_eq!(shown[0]["atResetPercent"], 87.3);

    // No record yet of two: they come last, in the forecaster's order.
    let mut missed = missed;
    missed[1] = None;
    missed[3] = None;
    set.set(
        "agent-a|week",
        Some("maker/acme"),
        said(None, rules(missed)),
    );
    let answer = compared("/v1/limits/forecast/compare?account=acme&window=week");
    let rules_of = |answer: &Value| answer["rules"].as_array().unwrap().clone();
    let last: Vec<Value> = rules_of(&answer)[12..].to_vec();
    assert_eq!(last[0]["rule"], "average-pace");
    assert_eq!(last[1]["rule"], "past-moments");
    assert!(last.iter().all(|it| it.get("typicalMissPercent").is_none()));

    // Withheld: every rule still, none of them shown, and why.
    let withheld = said(Some(Unsaid::NoBetterThanPace), rules(missed));
    set.set("agent-a|week", Some("maker/acme"), withheld);
    let answer = compared("/v1/limits/forecast/compare?account=acme&window=week");
    assert_eq!(answer["why"], "noBetterThanPace");
    assert_eq!(rules_of(&answer).len(), 14);
    assert!(rules_of(&answer).iter().all(|it| it["shown"] == false));

    // Nothing worked out yet: why, and no rule.
    let answer = compared("/v1/limits/forecast/compare?account=glob&window=week");
    assert_eq!(answer["why"], "building", "{answer}");
    assert_eq!(answer["rules"], json!([]));
    assert!(answer.get("ownWindows").is_none() && answer.get("chosen").is_none());

    // No such limit, no window, and a window that two accounts have.
    let status = |target: &str| get(target).status;
    assert_eq!(
        status("/v1/limits/forecast/compare?account=acme&window=day"),
        404
    );
    assert_eq!(status("/v1/limits/forecast/compare?account=acme"), 400);
    assert_eq!(status("/v1/limits/forecast/compare?window=week"), 400);
}

/// Nothing spent since the reading: the live level is the reading, `live_estimate` 0, and the
/// age still says how far the spend behind it was read (the rotation controller trusts a
/// level only as an estimate, so it must tell the two apart).
#[test]
fn a_live_level_that_is_the_reading_says_it_is_not_an_estimate() {
    use pacer_ports::LiveNow;
    use pacer_ports::testing::SetForecasts;

    let read = NOW - 10 * 60 * 1000;
    let facts = vec![
        link("s1", "acme", NOW - DAY),
        reading("acme", read, 41, NOW + DAY),
    ];
    let set = std::sync::Arc::new(SetForecasts::default());
    let keep = Keep::default();
    keep.forecast_with(Box::new(std::sync::Arc::clone(&set)));
    let live = LiveNow {
        percent: 41.0,
        is_estimate: false,
        whole: 41.0,
        added: 0.0,
        basis: "tier".to_owned(),
        rule: "pooled".to_owned(),
        until: UtcMs(read + HOUR),
        range: None,
        fed: UtcMs(NOW - 20_000),
    };
    set.set_live("agent-a|week", Some("maker/acme"), live);
    let store = MemoryStore::with_id(WriterId::new("w1"));
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    let (names, zone, online) = (names(), Zone::utc(), LimitsOnline::default());
    let answers = Answers {
        store: &store,
        names: &names,
        keep: &keep,
        zone: &zone,
        now: UtcMs(NOW),
        lag: None,
        online: &online,
        said_again: &[],
        version: "0",
        switcher: &Switcher::default,
        logins: None,
    };
    let metrics = answers.metrics(None).unwrap().text();
    let line = |name: &str| {
        let found = metrics.lines().find(|line| line.starts_with(name));
        found
            .unwrap_or_else(|| panic!("{name}: {metrics}"))
            .to_owned()
    };
    assert!(line("pacer_rate_limit_live_estimate{").ends_with(" 0"));
    assert!(line("pacer_rate_limit_live_used_ratio{").ends_with(" 0.41"));
    assert!(line("pacer_rate_limit_used_ratio{").ends_with(" 0.41"));
    assert!(line("pacer_rate_limit_live_whole_ratio{").ends_with(" 0.41"));
    assert!(line("pacer_rate_limit_live_age_seconds{").ends_with(" 20"));
    assert!(line("pacer_rate_limit_live_basis_info{").contains("basis=\"tier\""));
}

/// The file that paused sessions wait on is judged as the gate judges (`crate::room`): a window
/// read under any limit can be over one by its estimate, and then it is full there too.
#[test]
fn what_paused_sessions_wait_on_is_judged_on_every_estimate() {
    use pacer_ports::LiveNow;
    use pacer_ports::testing::SetForecasts;

    let read = NOW - 2 * 60 * 1000;
    let facts = vec![
        link("s1", "acme", NOW - DAY),
        reading("acme", read, 41, NOW + DAY),
    ];
    let set = std::sync::Arc::new(SetForecasts::default());
    let keep = Keep::default();
    keep.forecast_with(Box::new(std::sync::Arc::clone(&set)));
    let live = LiveNow {
        percent: 99.0,
        is_estimate: true,
        whole: 99.0,
        added: 58.0,
        basis: "own".to_owned(),
        rule: "per-kind".to_owned(),
        until: UtcMs(read + HOUR),
        range: None,
        fed: UtcMs(NOW - 20_000),
    };
    set.set_live("agent-a|week", Some("maker/acme"), live);
    let store = MemoryStore::with_id(WriterId::new("w1"));
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    let (names, zone, online) = (names(), Zone::utc(), LimitsOnline::default());
    let answers = Answers {
        store: &store,
        names: &names,
        keep: &keep,
        zone: &zone,
        now: UtcMs(NOW),
        lag: None,
        online: &online,
        said_again: &[],
        version: "0",
        switcher: &Switcher::default,
        logins: None,
    };
    let judged = answers.judged().unwrap();
    let week = judged.windows.iter().find(|window| window.id == "week");
    let week = week.unwrap_or_else(|| panic!("{judged:?}"));
    assert_eq!(week.percent, 99.0);
    assert_eq!(week.live.as_ref().map(|live| live.reading), Some(41.0));
}

/// The live estimate beside the reading, where the forecaster has one, in every answer that
/// says it (`core/docs/api.md`, `core/docs/widget-file.md`): `/v1/limits`, `/metrics` and the
/// widgets' file. None while the requests are read more than a minute late.
#[test]
fn the_live_estimate_is_said_beside_the_reading() {
    use pacer_ports::LiveNow;
    use pacer_ports::testing::SetForecasts;

    let read = NOW - 10 * 60 * 1000;
    let facts = vec![
        link("s1", "acme", NOW - DAY),
        link("s2", "globex", NOW - DAY),
        reading("acme", read, 41, NOW + DAY),
        reading("globex", read, 12, NOW + DAY),
    ];
    let set = std::sync::Arc::new(SetForecasts::default());
    let keep = Keep::default();
    keep.forecast_with(Box::new(std::sync::Arc::clone(&set)));
    let live = LiveNow {
        percent: 42.6,
        is_estimate: true,
        whole: 42.0,
        added: 1.0,
        basis: "own".to_owned(),
        rule: "per-kind".to_owned(),
        until: UtcMs(read + HOUR),
        range: Some((42.0, 44.0)),
        // What was spent was taken in half a minute ago.
        fed: UtcMs(NOW - 30_000),
    };
    set.set_live("agent-a|week", Some("maker/acme"), live);
    let store = MemoryStore::with_id(WriterId::new("w1"));
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    let (names, zone, online) = (names(), Zone::utc(), LimitsOnline::default());
    let answers = |lag| Answers {
        store: &store,
        names: &names,
        keep: &keep,
        zone: &zone,
        now: UtcMs(NOW),
        lag,
        online: &online,
        said_again: &[],
        version: "0",
        switcher: &Switcher::default,
        logins: None,
    };
    let now = answers(None);
    let all = json(&now.all_limits().unwrap());
    let accounts = all["accounts"].as_array().unwrap();
    let week = |name: &str| {
        let one = accounts.iter().find(|it| it["account"] == name).unwrap();
        one["limits"]["week"].clone()
    };
    let acme = week("acme");
    assert_eq!(acme["usedPercent"], 41.0);
    let said: BTreeMap<&str, Value> = [
        ("livePercentage", json!(42.6)),
        ("liveIsEstimate", json!(true)),
        ("liveWholePercentage", json!(42.0)),
        ("liveAsOf", json!("2026-03-07T11:59:30Z")),
        ("liveAddedPoints", json!(1.0)),
        ("liveBasis", json!("own")),
        ("liveUntil", json!("2026-03-07T12:50:00Z")),
        ("liveRule", json!("per-kind")),
        ("liveLowPercent", json!(42.0)),
        ("liveHighPercent", json!(44.0)),
    ]
    .into();
    for (field, value) in &said {
        assert_eq!(&acme[*field], value, "{field}: {acme}");
    }
    // Nothing of an estimate where the forecaster has none.
    let globex = week("globex");
    let fields = globex.as_object().unwrap().keys();
    assert!(
        fields.clone().all(|field| !field.starts_with("live")),
        "{globex}"
    );

    // What it was asked: the reading and when it was read.
    let asked: Vec<_> = set
        .asked_live()
        .into_iter()
        .flat_map(|(_, it)| it)
        .collect();
    assert!(
        asked.iter().all(|it| it.read_at == UtcMs(read)),
        "{asked:?}"
    );
    assert!(asked.iter().any(|it| it.percent == 41.0), "{asked:?}");

    let metrics = now.metrics(None).unwrap().text();
    let acme_metric = |name: &str| {
        let line = metrics
            .lines()
            .find(|line| line.starts_with(name) && line.contains("account=\"acme\""));
        line.unwrap_or_else(|| panic!("{name}: {metrics}"))
            .to_owned()
    };
    assert!(acme_metric("pacer_rate_limit_live_used_ratio{").ends_with(" 0.426"));
    assert!(acme_metric("pacer_rate_limit_live_whole_ratio{").ends_with(" 0.42"));
    assert!(acme_metric("pacer_rate_limit_live_estimate{").ends_with(" 1"));
    assert!(acme_metric("pacer_rate_limit_live_age_seconds{").ends_with(" 30"));
    assert!(acme_metric("pacer_rate_limit_live_basis_info{").contains("basis=\"own\""));
    assert!(!metrics.contains("pacer_rate_limit_live_used_ratio{account=\"globex\""));

    let widgets = json(&now.widgets().unwrap());
    let windows = widgets["accounts"].as_array().unwrap().iter();
    let windows: Vec<&Value> = windows
        .flat_map(|it| it["windows"].as_array().unwrap())
        .collect();
    let acme = windows.iter().find(|it| it["usedPercent"] == 41.0).unwrap();
    assert_eq!(acme["livePercentage"], 42.6);
    assert_eq!(acme["liveIsEstimate"], true);
    assert_eq!(acme["liveUntil"], "2026-03-07T12:50:00Z");
    let globex = windows.iter().find(|it| it["usedPercent"] == 12.0).unwrap();
    assert!(globex.get("livePercentage").is_none(), "{globex}");

    // It is as old as what it counts: requests read 20 s late make it 20 s older.
    let late = json(&answers(Some(20)).all_limits().unwrap());
    assert!(
        late.to_string()
            .contains("\"liveAsOf\":\"2026-03-07T11:59:10Z\""),
        "{late}"
    );
    // Spend still waiting to be read would leave it low.
    let late = json(&answers(Some(61)).all_limits().unwrap());
    assert!(!late.to_string().contains("livePercentage"), "{late}");
}

/// What the alerts judge by: an estimate where one stands, and where one stood down for a reason
/// of its own, that it did, so that a line only it told of can be told by the readings.
#[test]
fn the_alerts_are_told_of_an_estimate_and_of_one_that_stood_down() {
    use pacer_alerts::{Memory, Wants};
    use pacer_domain::settings::SettingName;
    use pacer_ports::LiveNow;
    use pacer_ports::testing::SetForecasts;

    let read = NOW - 10 * 60 * 1000;
    let facts = vec![
        link("s1", "acme", NOW - DAY),
        link("s2", "globex", NOW - DAY),
        reading("acme", read, 41, NOW + DAY),
        reading("globex", read, 12, NOW + DAY),
    ];
    let set = std::sync::Arc::new(SetForecasts::default());
    let keep = Keep::default();
    keep.forecast_with(Box::new(std::sync::Arc::clone(&set)));
    let live = LiveNow {
        percent: 42.6,
        is_estimate: true,
        whole: 42.0,
        added: 1.0,
        basis: "own".to_owned(),
        rule: "per-kind".to_owned(),
        until: UtcMs(read + HOUR),
        range: None,
        fed: UtcMs(NOW),
    };
    set.set_live("agent-a|week", Some("maker/acme"), live);
    set.set_live_down("agent-a|week", Some("maker/globex"));
    let store = MemoryStore::with_id(WriterId::new("w1"));
    let mut ledger = store.writer(WriterRole::Daemon).unwrap();
    let batch = Batch {
        facts,
        ..Batch::default()
    };
    ledger.apply(batch, &FlatRules::default()).unwrap();
    drop(ledger);
    let (names, zone, online) = (names(), Zone::utc(), LimitsOnline::default());
    let answers = Answers {
        store: &store,
        names: &names,
        keep: &keep,
        zone: &zone,
        now: UtcMs(NOW),
        lag: None,
        online: &online,
        said_again: &[],
        version: "0",
        switcher: &Switcher::default,
        logins: None,
    };
    let wants = |estimates: bool| {
        let settings = [
            (SettingName::AlertsOn, json!(true)),
            (SettingName::AlertEstimates, json!({ "on": estimates })),
        ];
        Wants::read(settings.into_iter().map(|(name, value)| {
            let change = name.change(Some(value), UtcMs(0), WriterId::new("w1"));
            (name, change)
        }))
    };
    let judged = |estimates: bool| {
        let limits = answers.limits_to_judge(&wants(estimates), &Memory::default());
        let limits = limits.unwrap().into_iter();
        let of = |it: &pacer_alerts::Limit| it.account.as_ref().map(ToString::to_string);
        let limits = limits.map(|it| (of(&it), (it.estimate, it.estimate_down)));
        limits.collect::<BTreeMap<_, _>>()
    };
    let by_estimates = judged(true);
    assert_eq!(
        by_estimates.get(&Some("maker/acme".to_owned())),
        Some(&(Some(42.0), false)),
        "{by_estimates:?}"
    );
    assert_eq!(
        by_estimates.get(&Some("maker/globex".to_owned())),
        Some(&(None, true)),
        "{by_estimates:?}"
    );
    // Not asked where nobody wants alerts by estimates.
    let by_readings = judged(false);
    assert!(
        by_readings.values().all(|it| *it == (None, false)),
        "{by_readings:?}"
    );
}
