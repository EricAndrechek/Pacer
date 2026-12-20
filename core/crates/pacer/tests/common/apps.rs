//! Whether an answer is the one that the app's own code gave to the same question, from the
//! same history.

use super::history::testdata;

/// What the app says of a window and the core cannot: `docs/api.md` has the reasons.
const NOT_SERVED: [&str; 1] = ["burnPercentPerHour"];

/// What the core says and the app does not, and what only who runs all the time can say: the
/// app did not, when it answered these.
const NEW_HERE: [&str; 3] = ["allUnderstood", "ingestLagSeconds", "lengthSeconds"];

/// The metrics that tell of a forecast or of the app itself. The last one is served, but the
/// app's has the number of its build too.
const NOT_MEASURED: [&str; 5] = [
    "pacer_ingest_lag_seconds",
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

/// What the app knew of from a part of it that its code did not have when it answered these:
/// the programs on an account came from watching them as it ran. What is in it is left out.
const NOT_WATCHED: &str = "\"clients\" : [";

/// The lines that say something, without those that the core does not serve of windows.
fn lines<'a>(answer: &'a str, question: &str) -> Vec<&'a str> {
    if question.starts_with("/metrics") {
        let lines = answer.lines();
        return lines
            .filter(|line| !NOT_MEASURED.contains(&metric(line)))
            .collect();
    }
    // Until the line that ends it, which is as far in.
    let mut watched: Option<usize> = None;
    let lines = answer.lines().filter(move |line| {
        let indent = line.len() - line.trim_start().len();
        match watched {
            Some(at) if indent == at && line.trim_start().starts_with(']') => {
                watched = None;
                true
            }
            Some(_) => false,
            None => {
                if line.trim_start().starts_with(NOT_WATCHED) && !line.trim_end().ends_with(']') {
                    watched = Some(indent);
                }
                true
            }
        }
    });
    let lines = lines.map(|line| line.trim_end_matches(','));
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

pub fn is_as_the_app_has_it(ours: &str, file: &str, question: &str) {
    let apps = testdata(&format!("api/{file}"));
    let (ours, apps) = (lines(ours, question), lines(&apps, question));
    for (nth, (ours, apps)) in ours.iter().zip(&apps).enumerate() {
        assert!(
            is_same(ours, apps),
            "{question}, line {nth}: the app has {apps}, this {ours}"
        );
    }
    assert_eq!(ours.len(), apps.len(), "{question}");
}
