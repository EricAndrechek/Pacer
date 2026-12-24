//! What the command says once it is done.

use std::collections::{BTreeMap, BTreeSet};

use pacer_import_mac::{Check, Held, Kind, Landed, Left, OldStore, SetUp, TakenIn, Why};

use crate::usage::grouped;

/// `for_later` is what else has to be read before all of it can be here.
pub fn answer(
    old: &OldStore,
    taken: &TakenIn,
    set_up: &SetUp,
    check: &Check,
    for_later: Option<&str>,
) -> String {
    let mut lines = vec![];
    let lacks = old.lacks();
    if !lacks.is_empty() {
        let lacks = lacks.join(", ");
        lines.push(format!(
            "The file is of an older app and does not have: {lacks}."
        ));
    }
    if !old.has_preferences() {
        lines.push(
            "The app's preferences are not beside the file. Its alerts for whole limits, for days \
             and for resets are only there, and so is its local API."
                .to_owned(),
        );
    }
    if taken.went_on {
        lines.push("Went on where the last run was stopped.".to_owned());
    }
    lines.push(format!(
        "Taken in: {}, {}, {} and {}.",
        counted(taken.requests.added, "request"),
        counted(taken.readings.added, "reading of limits"),
        counted(taken.links.added, "login"),
        counted(taken.folders.added, "folder"),
    ));
    if taken.corrected > 0 {
        let logins = counted(taken.corrected, "login");
        lines.push(format!(
            "Corrected: {logins} that the app has found wrong since the last import."
        ));
    }
    if !set_up.stored.is_empty() {
        let stored = set_up.stored.iter();
        let stored: Vec<_> = stored
            .map(|(kind, all)| counted(*all, called(*kind)))
            .collect();
        lines.push(format!("Set up as in the app: {}.", stored.join(", ")));
    }
    lines.push(String::new());
    lines.extend(requests(check));
    lines.push(held("Minutes of limits", check.readings));
    if check.unnamed > 0 {
        let rows = counted(check.unnamed, "row");
        lines.push(format!("  {rows} of limits say no share or no name"));
    }
    if check.paid_alone > 0 {
        let amounts = grouped(check.paid_alone);
        lines.push(format!(
            "  {amounts} left out: what you paid beyond your plan, where the app noted no limit \
             with it"
        ));
    }
    lines.push(held("Logins", check.links));
    lines.push(held("Folders", check.folders));
    lines.push(held("Settings", check.settings));
    lines.extend(not_set_up(set_up));
    lines.push(String::new());
    lines.extend(worked_out(check));
    lines.push(String::new());
    lines.push(match (check.holds(), for_later) {
        (true, _) => "Everything is here that should be.".to_owned(),
        (false, Some(why)) => why.to_owned(),
        (false, None) => {
            "Something is missing or wrong, so do not delete the old store. Run it again: what \
                  is missing is then taken in."
                .to_owned()
        }
    });
    lines.join("\n") + "\n"
}

fn requests(check: &Check) -> Vec<String> {
    let requests = &check.requests;
    let mut lines = vec![format!(
        "{:<18} {} there, {} the same here",
        "Requests",
        grouped(requests.there),
        grouped(requests.same())
    )];
    let left = requests.left.iter().map(|(why, rows)| {
        let why = match why {
            Why::MadeUp => "left out: no model was asked",
            Why::MayBeKnown => "left out: without an id, and their transcript is here",
            Why::Unread => {
                "left out for now: without an id, and some transcripts could not be opened"
            }
            Why::Twice => "left out: without an id, and like another one",
            Why::Unreadable => "left out: they say what cannot be",
        };
        (*rows, why)
    });
    let others = [
        (
            requests.moved,
            "that a transcript or telemetry tells the same, only at another time",
        ),
        (
            requests.otherwise,
            "that a transcript or telemetry tells otherwise, which counts",
        ),
        (requests.missing, "MISSING"),
        (requests.wrong, "WRONG"),
        (requests.less, "COUNTED FOR LESS THAN THE APP HAD"),
        (requests.more, "COUNTED FOR MORE THAN ANYBODY SAYS"),
        (
            requests.uneven,
            "DAYS OF A MODEL AND ACCOUNT THAT DO NOT COME OUT EVEN",
        ),
        (requests.newer, "only here: newer"),
        (requests.never_read, "only here: the app never read them"),
        (
            requests.of_another_file,
            "only here: from another file of the app's",
        ),
    ];
    let all = left.chain(others).filter(|(rows, _)| *rows > 0);
    lines.extend(all.map(|(rows, what)| format!("  {} {what}", grouped(rows))));
    lines
}

fn called(kind: Kind) -> &'static str {
    match kind {
        Kind::Pair => "pair of projects",
        Kind::Color => "color",
        Kind::Seed => "color of the app's own",
        Kind::Budget => "budget",
        Kind::Collection => "collection",
        Kind::Folders => "list of a collection's folders",
        Kind::Name => "account that you named",
        Kind::Limit => "limit with alerts",
        Kind::Rule => "rule for alerts",
        Kind::Alert => "alert for days or resets",
        Kind::Port => "port of the local API",
        Kind::Token => "token of the local API",
        Kind::Desktops => "list of Claude Desktop's folders",
        Kind::Logins => "switch that Claude Desktop's logins are read",
    }
}

/// In `/v1/store`, as `core/docs/api.md` has them. A word never changes what it means.
pub fn word(left: Left) -> &'static str {
    match left {
        Left::OfOneAccount => "account_alert",
        Left::OneRepository => "kept_apart",
        Left::InAnothers => "in_another_project",
        Left::OfTheSwitcher => "switcher_name",
        Left::Api => "api",
        Left::Token => "api_token",
        Left::Unreadable => "unreadable",
        Left::OfDesktops => "desktop_transcripts",
        Left::Pace => "pace_alerts",
        Left::Estimates => "estimate_alerts",
        Left::Muted => "muted_alerts",
    }
}

fn not_set_up(set_up: &SetUp) -> Vec<String> {
    let otherwise = (
        set_up.otherwise,
        "that somebody set otherwise here, which counts",
    );
    let left = set_up.left.iter().map(|(why, names)| {
        let why = match why {
            Left::OfOneAccount => {
                "left out: alerts for a limit of one account, which here are for all"
            }
            Left::OneRepository => {
                "left out: folders that were kept apart, and are of one repository"
            }
            Left::InAnothers => {
                "left out: projects of which a part is in another project of the app's"
            }
            Left::OfTheSwitcher => "left out: names of accounts that an account switcher gave them",
            Left::Api => {
                "left out: the local API, which cannot have such an address or such a token here"
            }
            Left::Token => "left out: the token of the local API, which is open here without one",
            Left::Unreadable => "left out: they say what cannot be",
            Left::OfDesktops => {
                "left out: folders with transcripts of a Claude Desktop, read only where \
                 CLAUDE_CONFIG_DIR names them"
            }
            Left::Pace => "left out: alerts that a limit will be full before it resets",
            Left::Estimates => "left out: alerts by estimates between two readings",
            Left::Muted => "left out: alerts that were muted until a reset, and are not any more",
        };
        (names.len() as u64, why)
    });
    let all = std::iter::once(otherwise).chain(left);
    let lines = all.filter(|(number, _)| *number > 0);
    lines
        .map(|(number, what)| format!("  {} {what}", grouped(number)))
        .collect()
}

fn held(what: &str, held: Held) -> String {
    let Held {
        there,
        missing,
        wrong,
    } = held;
    let there = grouped(there);
    match (missing, wrong) {
        (0, 0) => format!("{what:<18} {there} there, all here"),
        _ => format!(
            "{what:<18} {there} there, {} MISSING, {} WRONG",
            grouped(missing),
            grouped(wrong)
        ),
    }
}

/// What can be told better at any time, and fails nothing.
fn worked_out(check: &Check) -> Vec<String> {
    let cost = &check.cost;
    let mut lines = vec![format!(
        "{:<18} {} of {} days of a model cost the same, ${:.2} here and ${:.2} there; {} count \
         other tokens",
        "Cost",
        grouped(cost.compared - cost.differ),
        grouped(cost.compared),
        cost.here,
        cost.there,
        grouped(cost.not_compared),
    )];
    if cost.unpriced > 0 {
        let requests = counted(cost.unpriced, "request");
        lines.push(format!("  {requests} without a price here"));
    }
    let whose = &check.whose;
    lines.push(format!(
        "{:<18} {} requests of the same one, {} of another, {} of nobody known here, {} of \
         nobody known there",
        "Accounts",
        grouped(whose.same),
        grouped(whose.another),
        grouped(whose.nobody_here),
        grouped(whose.nobody_there),
    ));
    let projects = Projects::of(&check.projects);
    lines.push(format!(
        "{:<18} {} there: {} are one here too, {} are together with others, {} are in several, \
         {} in none",
        "Projects",
        grouped(check.projects.len() as u64),
        grouped(projects.same),
        grouped(projects.joined),
        grouped(projects.split),
        grouped(projects.none),
    ));
    lines
}

/// How the app's projects are found again.
#[derive(Debug, Default, PartialEq, Eq)]
struct Projects {
    /// All of it is in one project here, which has nothing of another one of the app's.
    same: u64,
    /// In one, with others.
    joined: u64,
    split: u64,
    none: u64,
}

impl Projects {
    fn of(map: &BTreeMap<String, BTreeMap<Landed, u64>>) -> Self {
        let mut sources: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
        for (project, landed) in map {
            for here in landed.keys().flatten() {
                sources.entry(here).or_default().insert(project);
            }
        }
        let mut found = Self::default();
        for landed in map.values() {
            let mut here = landed.keys().flatten();
            match (here.next(), here.next()) {
                (None, _) => found.none += 1,
                (Some(_), Some(_)) => found.split += 1,
                (Some(only), None) if sources[only].len() > 1 => found.joined += 1,
                (Some(_), None) => found.same += 1,
            }
        }
        found
    }
}

/// `1 request`, `1,234 requests`
pub fn counted(number: u64, what: &str) -> String {
    let many = match what.split_once(' ') {
        Some((what, of)) => format!("{what}s {of}"),
        None => format!("{what}s"),
    };
    format!(
        "{} {}",
        grouped(number),
        if number == 1 { what } else { &many }
    )
}

#[cfg(test)]
mod tests {
    use pacer_domain::ProjectId;

    use super::*;

    #[test]
    fn projects_are_counted_once_each() {
        let map = [
            ("same", vec![Some("a")]),
            ("one-clone", vec![Some("b")]),
            ("another-clone", vec![Some("b")]),
            ("split", vec![Some("c"), Some("d"), None]),
            ("none", vec![None]),
        ];
        let map = map.into_iter().map(|(project, landed)| {
            let landed = landed.into_iter().map(|it| (it.map(ProjectId::new), 1));
            (project.to_owned(), landed.collect())
        });
        let expected = Projects {
            same: 1,
            joined: 2,
            split: 1,
            none: 1,
        };
        assert_eq!(Projects::of(&map.collect()), expected);
    }

    #[test]
    fn one_is_one() {
        assert_eq!(counted(1, "reading of limits"), "1 reading of limits");
        assert_eq!(
            counted(1234, "reading of limits"),
            "1,234 readings of limits"
        );
    }
}
