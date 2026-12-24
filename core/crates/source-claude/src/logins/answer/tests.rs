use pacer_domain::{Fact, WindowKind};
use serde_json::json;

use super::*;

/// The shape of a real answer, as the Mac's tests have it, with other numbers and names.
pub const ANSWER: &str = r#"{
  "five_hour": {"utilization": 39, "resets_at": "2026-12-18T14:19:59.943648+00:00"},
  "seven_day": {"utilization": 71.0, "resets_at": "2026-12-20T09:59:59Z"},
  "seven_day_opus": null,
  "seven_day_oauth_apps": null,
  "lunar_month": {"utilization": 4, "resets_at": null},
  "extra_usage": {"is_enabled": true, "monthly_limit": 5000, "used_credits": 120.0,
                  "utilization": 2.4, "currency": "USD"},
  "member_dashboard_available": false,
  "limits": [
    {"kind": "session", "group": "session", "percent": 39, "severity": "normal",
     "resets_at": "2026-12-18T14:19:59Z", "scope": null, "is_active": false},
    {"kind": "weekly_all", "group": "weekly", "percent": 71, "severity": "warning",
     "resets_at": "2026-12-20T09:59:59Z", "scope": null, "is_active": true},
    {"kind": "weekly_scoped", "group": "weekly", "percent": 88, "severity": "normal",
     "resets_at": "2026-12-20T09:59:59Z",
     "scope": {"model": {"id": null, "display_name": "Saga"}, "surface": null},
     "is_active": false}
  ]
}"#;

fn from(answer: &str) -> Option<Vec<LimitReading>> {
    let account = AccountId::in_realm("anthropic", "acme");
    let heard = Heard {
        writer: &WriterId::new("w1"),
        account: Some(&account),
        at: UtcMs(1_797_595_200_000),
    };
    read(answer.as_bytes(), &heard)
}

#[test]
fn every_window_is_read_once_with_what_is_known_of_it() {
    let readings = from(ANSWER).unwrap();
    let told: Vec<_> = readings
        .iter()
        .map(|it| (it.window.as_str(), it.name(), it.amount.fraction))
        .collect();
    assert_eq!(
        told,
        [
            ("five_hour", "5h".to_owned(), Some(0.39)),
            ("lunar_month", "lunar_month".to_owned(), Some(0.04)),
            ("seven_day", "7d".to_owned(), Some(0.71)),
            ("weekly_scoped", "Saga".to_owned(), Some(0.88)),
        ]
    );
    for reading in &readings {
        assert_eq!(Fact::from(reading.clone()).check(), Ok(()));
        assert_eq!(reading.at_end, [AtEnd::Budget, AtEnd::Blocked]);
        assert_eq!((reading.step, reading.low_by), (Some(0.01), None));
        assert_eq!(reading.source.as_str(), "usage-endpoint");
    }
    assert_eq!(readings[0].resets, Some(UtcMs(1_797_603_599_943)));
    let of_model = &readings[3];
    assert_eq!(of_model.scope, LimitScope::Model);
    assert_eq!(of_model.scope_of.as_deref(), Some("Saga"));
    assert_eq!(of_model.kind, WindowKind::Fixed);

    let extra = |nth: usize, name| readings[nth].extras.get(&provider(), name);
    let listed: Vec<_> = readings
        .iter()
        .map(|it| (it.binding, it.severity.as_deref()))
        .collect();
    let expected = [
        (Some(false), Some("normal")),
        (None, None), // only among the names, where nothing says it
        (Some(true), Some("warning")),
        (Some(false), Some("normal")),
    ];
    assert_eq!(listed, expected);
    assert_eq!(extra(2, "is_active"), None);
    // Of the account and of no limit: once, beside the first.
    assert_eq!(
        extra(0, "extra_usage").unwrap()["used_credits"],
        json!(120.0)
    );
    assert_eq!(extra(0, "member_dashboard_available"), Some(&json!(false)));
}

#[test]
fn a_limit_nobody_has_seen_is_a_limit() {
    let readings = from(
        r#"{"limits": [
        {"kind": "monthly_scoped", "percent": 12, "group": "monthly", "colour": "blue",
         "scope": {"model": {"id": "mdl_n", "display_name": "Neptune"}, "surface": "api"}},
        {"kind": "session", "percent": 5},
        {"kind": "weekly_all", "percent": 6, "scope": {"surface": "desktop"}},
        {"percent": 7}, {"kind": "x"}, {"kind": "y", "percent": -1}, 8, null,
        {"kind": "", "percent": 1}]}"#,
    );
    let readings = readings.unwrap();
    let told: Vec<_> = readings.iter().map(LimitReading::identity).collect();
    let expected = [
        "monthly_scoped|mdl_n · api|",
        "five_hour",
        "seven_day||desktop",
    ];
    assert_eq!(told, expected);
    assert_eq!(readings[0].length_ms, None);
    let colour = readings[0].extras.get(&provider(), "colour");
    assert_eq!(colour, Some(&json!("blue")));
}

#[test]
fn an_answer_that_is_none_is_told_from_one_with_nothing_in_it() {
    for other in [
        "",
        "<html>",
        "[]",
        "{}",
        r#"{"error":{"type":"x"}}"#,
        r#"{"five_hour":{"utilization":1e999}}"#,
    ] {
        assert_eq!(from(other), None, "{other}");
    }
    assert_eq!(from(r#"{"five_hour":null,"seven_day":null}"#), Some(vec![]));
    let odd = r#"{"five_hour":{"utilization":null},"seven_day":{"utilization":"9"},"limits":7}"#;
    assert_eq!(from(odd), Some(vec![]));
    // Long ones and many are not kept.
    let many: Vec<_> = (0..100).map(|n| format!("\"n{n}\":1")).collect();
    let long = format!(
        r#"{{"a":"{}","five_hour":{{"utilization":1}},{}}}"#,
        "x".repeat(1000),
        many.join(",")
    );
    let size = serde_json::to_string(&from(&long).unwrap()[0].extras).unwrap();
    assert!(size.len() < 1000, "{size}");
}

#[test]
fn what_a_switcher_heard_is_its_word() {
    let told = |name: &str, is_model, percent| Told {
        name: name.to_owned(),
        is_model,
        percent,
        resets: None,
    };
    let windows = [
        told("five_hour", false, 5.0),
        told("spend", false, 50.0),
        told("Saga", true, 12.5),
        told("seven_day", false, f64::NAN),
    ];
    let heard = Heard {
        writer: &WriterId::new("w1"),
        account: None,
        at: UtcMs(5),
    };
    let readings = shared(&windows, &heard);
    let told: Vec<_> = readings
        .iter()
        .map(|it| (it.identity(), it.amount.fraction.unwrap()))
        .collect();
    assert_eq!(
        told,
        [
            ("five_hour".to_owned(), 0.05),
            ("weekly_scoped|Saga|".to_owned(), 0.125)
        ]
    );
    assert_eq!(readings[0].source.as_str(), "claude-swap");
    assert!(readings.iter().all(LimitReading::is_asked));
}

/// What is asked for is the level of its moment, whoever's token asked: a lower one is believed
/// at once (`pacer_domain::gate::believe`).
#[test]
fn what_the_usage_endpoint_answers_was_asked_for() {
    let readings = from(ANSWER).unwrap();
    assert!(!readings.is_empty());
    assert!(readings.iter().all(LimitReading::is_asked));
    assert!(readings.iter().all(|it| it.session.is_none()));
}

#[test]
fn the_date_of_an_answer() {
    let at = |text| date(text).map(|at| at.0);
    assert_eq!(at("Fri, 18 Dec 2026 12:00:07 GMT"), Some(1_797_595_207_000));
    let wrong = [
        "",
        "Fri",
        "Fri, 18 ecJ 2026 12:00:07 GMT",
        "Fri, 18 Dec",
        "18 Dec 2026",
    ];
    assert_eq!(wrong.map(at), [None; 5]);
}
