use pacer_domain::Day;
use pacer_domain::settings::SettingName;
use serde_json::{Value, json};

use super::*;
use crate::testing::*;

fn cost(today: f64) -> Spent {
    Spent {
        all: Sums {
            today,
            ..Sums::default()
        },
        ..Spent::default()
    }
}

fn day_cost(usd: f64) -> (SettingName, Value) {
    let value = json!({ "on": true, "usd": usd });
    (SettingName::AlertDayCost, value)
}

fn rule(id: &str, value: Value) -> (SettingName, Value) {
    (SettingName::AlertRule(id.to_owned()), value)
}

#[test]
fn a_day_says_once_that_it_cost_so_much() {
    let mut told = Told::with(&[day_cost(125.0)]);
    assert!(told.spends(&cost(120.0)).is_empty());
    assert_eq!(
        told.spends(&cost(130.0)),
        ["Pacer spend warning: Today's cost reached $130.00 (threshold $125.00)."]
    );
    assert!(told.spends(&cost(130.0)).is_empty());
    assert!(told.spends(&cost(140.0)).is_empty());

    // The next day begins with nothing, whoever looks.
    told.wants = wants(&[day_cost(3.0)]);
    told.today = Day(told.today.0 + 1);
    assert_eq!(told.spends(&cost(4.0)).len(), 1);
    told.restart();
    assert!(told.spends(&cost(4.0)).is_empty());
    assert!(told.spends(&cost(9.0)).is_empty());
}

#[test]
fn what_was_over_before_anybody_looked_is_no_news() {
    let mut told = Told::with(&[
        day_cost(50.0),
        rule(
            "r1",
            json!({ "name": "Busy", "metric": "day_cost", "above": 20, "on": true }),
        ),
        (
            SettingName::AlertDaySummary,
            json!({ "on": true, "hour": 9 }),
        ),
    ]);
    assert!(told.spends(&cost(120.0)).is_empty());
    assert!(told.spends(&cost(130.0)).is_empty());
    told.today = Day(told.today.0 + 1);
    assert_eq!(told.spends(&cost(60.0)).len(), 3);
}

#[test]
fn the_same_day_again_repeats_nothing() {
    let mut told = Told::with(&[day_cost(50.0)]);
    told.spends(&cost(10.0));
    assert_eq!(told.spends(&cost(60.0)).len(), 1);
    told.today = Day(told.today.0 + 1);
    told.spends(&cost(0.0));
    // Flying west.
    told.today = Day(told.today.0 - 1);
    assert!(told.spends(&cost(60.0)).is_empty());
}

#[test]
fn a_project_says_what_it_used_of_its_budget() {
    let spent = |today, before, day_usd, week_usd| Spent {
        budgets: vec![Budget {
            project: "git:github.com/acme/app".into(),
            name: "app".into(),
            day_usd,
            week_usd,
            spent: Sums {
                today,
                before,
                tokens: 0.0,
            },
        }],
        ..Spent::default()
    };
    let mut told = Told::with(&[]);
    assert!(
        told.spends(&spent(1.0, 60.0, Some(20.0), Some(80.0)))
            .is_empty()
    );
    assert_eq!(
        told.spends(&spent(20.0, 60.0, Some(20.0), Some(80.0))),
        [
            "Pacer project budget: app daily budget reached $20.0 (limit $20.0).",
            "Pacer project budget: app weekly budget reached $80.0 (limit $80.0).",
        ]
    );
    assert!(
        told.spends(&spent(30.0, 60.0, Some(20.0), Some(80.0)))
            .is_empty()
    );
    // It is over on the next day too, and says so again.
    told.today = Day(told.today.0 + 1);
    let next = spent(0.5, 90.0, Some(20.0), Some(80.0));
    assert_eq!(told.spends(&next).len(), 1);
    told.today = Day(told.today.0 + 1);
    assert!(told.spends(&spent(50.0, 50.0, None, Some(0.0))).is_empty());
}

#[test]
fn history_that_is_read_late_is_no_news() {
    let week = rule(
        "r1",
        json!({ "name": "Busy week", "metric": "week_cost", "above": 300, "on": true }),
    );
    let spent = |today, before| Spent {
        all: Sums {
            today,
            before,
            tokens: 0.0,
        },
        ..Spent::default()
    };
    let mut told = Told::with(&[week]);
    told.spends(&spent(0.0, 10.0));
    // An import has the last days of another computer.
    assert!(told.spends(&spent(1.0, 900.0)).is_empty());
    assert!(told.spends(&spent(2.0, 900.0)).is_empty());
    told.today = Day(told.today.0 + 1);
    assert_eq!(
        told.spends(&spent(1.0, 899.0)),
        ["Pacer alert: Busy week: Weekly cost (USD) reached $900 (threshold $300)."]
    );
}

/// That the days before were over it by themselves was no news. What is spent today is.
#[test]
fn what_is_spent_after_history_that_was_read_late_is_told() {
    let spent = |before, today| Spent {
        budgets: vec![Budget {
            project: "git:github.com/acme/app".into(),
            name: "app".into(),
            day_usd: None,
            week_usd: Some(80.0),
            spent: Sums {
                today,
                before,
                tokens: 0.0,
            },
        }],
        ..Spent::default()
    };
    let says = |looks: &[(f64, f64)]| {
        let mut told = Told::with(&[]);
        let looks = looks.iter().map(|(before, today)| {
            let said = told.spends(&spent(*before, *today));
            said.join(" ")
                .replace("Pacer project budget: app weekly budget reached ", "")
        });
        looks.collect::<Vec<_>>()
    };
    assert_eq!(
        says(&[
            (10.0, 0.0),
            (85.0, 0.0),
            (85.0, 20.0),
            (85.0, 75.0),
            (85.0, 300.0)
        ]),
        ["", "", "", "$160 (limit $80.0).", ""]
    );
    assert_eq!(
        says(&[(79.5, 0.0), (79.8, 0.3), (79.8, 60.0), (79.8, 70.0)]),
        ["", "", "$140 (limit $80.0).", ""]
    );
}

#[test]
fn a_rule_counts_what_it_says() {
    let all = Sums {
        today: 30.0,
        before: 200.0,
        tokens: 1_200_000.0,
    };
    let one = Sums {
        today: 12.5,
        ..Sums::default()
    };
    let of = |metric: &str, above: f64, account: Option<&str>, on: bool| {
        let name = "Busy";
        let mut value = json!({ "name": name, "metric": metric, "above": above, "on": on });
        if let Some(account) = account {
            value["account"] = account.into();
        }
        let mut told = Told::with(&[rule("r1", value)]);
        told.spends(&Spent::default());
        let said = told.spends(&Spent {
            all,
            accounts: [(account_id(), one)].into(),
            ..Spent::default()
        });
        said.join(" ").replace("Pacer alert: Busy: ", "")
    };
    fn account_id() -> pacer_domain::AccountId {
        account("one")
    }
    for (metric, above, account, said) in [
        (
            "day_cost",
            30.0,
            None,
            "Today's cost (USD) reached $30.0 (threshold $30.0).",
        ),
        (
            "week_cost",
            225.0,
            None,
            // What was before was read between the two looks.
            "",
        ),
        (
            "day_tokens",
            1e6,
            None,
            "Today's uncached tokens reached 1.2M (threshold 1.0M).",
        ),
        (
            "day_cost",
            12.0,
            Some("acme/one"),
            "Today's cost (USD) reached $12.5 (threshold $12.0).",
        ),
        ("day_cost", 20.0, Some("acme/one"), ""),
        ("day_cost", 1.0, Some("acme/gone"), ""),
        ("day_cost", 31.0, None, ""),
    ] {
        assert_eq!(of(metric, above, account, true), said, "{metric} {above}");
    }
    assert_eq!(of("day_cost", 1.0, None, false), "");
}

#[test]
fn a_day_is_summed_up_once_and_not_before_its_hour() {
    let value = json!({ "on": true, "hour": 21 });
    let mut told = Told::with(&[(SettingName::AlertDaySummary, value)]);
    let spent = |models: &[&str]| Spent {
        models: models.iter().map(|it| (*it).to_owned()).collect(),
        ..cost(1234.5)
    };
    told.hour = 20;
    assert!(told.spends(&spent(&["model-a"])).is_empty());
    assert!(!told.wants.needs_spent(20, &told.memory));
    told.hour = 22;
    assert!(told.wants.needs_spent(22, &told.memory));
    assert_eq!(
        told.spends(&spent(&["model-a"])),
        ["Pacer daily summary: $1,234.50 today on model-a."]
    );
    assert!(!told.wants.needs_spent(22, &told.memory));
    assert!(told.spends(&spent(&["model-a"])).is_empty());

    told.today = Day(told.today.0 + 1);
    assert!(
        told.spends(&Spent::default()).is_empty(),
        "nothing was spent"
    );
    let say = told.judge(NOON, &[], Some(&spent(&["acme/model-b", "model-a"])));
    assert_eq!(
        say.post[0].body,
        "$1,234.50 today across 2 models. Top: model-b."
    );
    assert!(say.post[0].is_quiet && say.post[0].mute.is_none());
    told.today = Day(told.today.0 + 1);
    assert_eq!(
        told.spends(&spent(&[])),
        ["Pacer daily summary: $1,234.50 today."]
    );
}
