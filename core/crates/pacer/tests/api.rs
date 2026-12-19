//! The answers of the API are the app's: `testdata/api/history.json` in a store of the
//! core, and beside each question what the app's own code answered from the same
//! (`PacerCore/Tests/PacerCoreTests/APIVectorTests.swift`).

#![allow(clippy::unwrap_used)]

mod common;

use pacer_daemon::Keep;
use pacer_daemon::answers::Answers;
use pacer_domain::Zone;

use common::Home;
use common::history::{history, ms, names, stored, testdata};

/// What the app says of a window and the core cannot: `docs/api.md` has the reasons. An
/// account has an `isActive` too, and the core says that.
const NOT_SERVED: [&str; 3] = ["isActive", "severity", "burnPercentPerHour"];

/// What the core says and the app does not.
const NEW_HERE: [&str; 1] = ["allUnderstood"];

/// The metrics that tell of a forecast or of the app itself. The last one is served, but the
/// app's has the number of its build too.
const NOT_MEASURED: [&str; 4] = [
    "pacer_rate_limit_will_hit",
    "pacer_rate_limit_burn_percent_per_hour",
    "pacer_api_data_age_seconds",
    "pacer_build_info",
];

/// What a line of `/metrics` is about.
fn metric(line: &str) -> &str {
    let line = line
        .trim_start_matches("# HELP ")
        .trim_start_matches("# TYPE ");
    line.split(['{', ' ']).next().unwrap()
}

/// The lines that say something, without those that the core does not serve of windows.
fn lines<'a>(answer: &'a str, question: &str) -> Vec<&'a str> {
    if question.starts_with("/metrics") {
        let lines = answer.lines();
        return lines
            .filter(|line| !NOT_MEASURED.contains(&metric(line)))
            .collect();
    }
    let lines = answer.lines().map(|line| line.trim_end_matches(','));
    let has_windows = question.starts_with("/v1/snapshot");
    let is_served = |line: &&str| {
        let field = line.trim_start().strip_prefix('"');
        let field = field.and_then(|rest| rest.split_once('"'));
        !field.is_some_and(|(field, _)| {
            NEW_HERE.contains(&field) || has_windows && NOT_SERVED.contains(&field)
        })
    };
    lines.filter(is_served).collect()
}

fn is_money(field: &str) -> bool {
    field.contains("USD") || field.contains("_cost_usd")
}

/// The same text. Dollars may differ in what the app's way of adding them up rounds.
fn is_same(ours: &str, apps: &str) -> bool {
    let number = |line: &str| -> Option<(String, f64)> {
        let (field, value) = line.split_once(" : ").or_else(|| line.rsplit_once(' '))?;
        Some((field.to_owned(), value.parse().ok()?))
    };
    ours == apps
        || number(ours).zip(number(apps)).is_some_and(|(ours, apps)| {
            ours.0 == apps.0 && is_money(&ours.0) && (ours.1 - apps.1).abs() < 1e-9
        })
}

#[test]
fn every_question_is_answered_as_the_app_answers_it() {
    let history = history();
    let home = Home::new();
    let store = stored(&history, &home);
    let names = names();
    let answers = Answers {
        store: &store,
        names: &names,
        keep: &Keep::default(),
        lag: None,
        version: "0",
        zone: &Zone::utc(),
        now: ms(&history.now),
    };
    for (file, question) in &history.questions {
        let reply = pacer_daemon::reply(&answers, question).unwrap();
        assert_eq!(reply.status, 200, "{question}: {}", reply.body);
        let apps = testdata(&format!("api/{file}"));
        let (ours, apps) = (lines(&reply.body, question), lines(&apps, question));
        for (nth, (ours, apps)) in ours.iter().zip(&apps).enumerate() {
            assert!(
                is_same(ours, apps),
                "{question}, line {nth}: the app has {apps}, this {ours}"
            );
        }
        assert_eq!(ours.len(), apps.len(), "{question}");
    }
}
